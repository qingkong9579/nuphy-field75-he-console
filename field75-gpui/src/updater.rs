//! 应用更新：只读 GitHub Releases、比较语义版本、校验下载的便携 EXE。
//!
//! 发布渠道固定为本项目的公开仓库；可用 `FIELD75_UPDATE_API` 指向兼容 JSON
//! 的本地测试服务（只允许 https 或本机 loopback http）。更新包必须同时通过
//! GitHub API 返回的 SHA-256 摘要、字节数、PE 文件头检查，才允许交给安装助手。

use std::fs::{self, File};
use std::io::{BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use base64::Engine as _;
use semver::Version;
use serde::Deserialize;
use sha2::{Digest, Sha256};

pub const REPOSITORY_URL: &str = "https://github.com/qingkong9579/nuphy-field75-he-console";
pub const RELEASES_URL: &str = "https://github.com/qingkong9579/nuphy-field75-he-console/releases";
pub const ISSUES_URL: &str = "https://github.com/qingkong9579/nuphy-field75-he-console/issues";
pub const API_LATEST_URL: &str =
    "https://api.github.com/repos/qingkong9579/nuphy-field75-he-console/releases/latest";
pub const ATOM_RELEASES_URL: &str =
    "https://github.com/qingkong9579/nuphy-field75-he-console/releases.atom";
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const RELEASE_ASSET_NAME: &str = "Field75HE.exe";
const MAX_RELEASE_JSON: u64 = 2 * 1024 * 1024;
const MAX_UPDATE_BYTES: u64 = 256 * 1024 * 1024;
const MIN_UPDATE_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstallAsset {
    pub name: String,
    pub url: String,
    /// GitHub API 直接提供的大小；Releases Feed 备用通道从下载响应头获知，初始为 0。
    pub size: u64,
    /// 小写 64 位 hex（不含 `sha256:` 前缀）。
    pub sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ReleaseInfo {
    pub tag: String,
    pub version: Version,
    pub title: String,
    pub notes: String,
    pub release_url: String,
    pub published_at: String,
    pub install: Option<InstallAsset>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum ReleaseCheck {
    UpToDate(ReleaseInfo),
    Available(ReleaseInfo),
}

impl ReleaseCheck {
    pub fn release(&self) -> &ReleaseInfo {
        match self {
            Self::UpToDate(info) | Self::Available(info) => info,
        }
    }

    pub fn is_available(&self) -> bool {
        matches!(self, Self::Available(_))
    }
}

#[derive(Deserialize)]
struct RawRelease {
    tag_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    html_url: String,
    #[serde(default)]
    body: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
    #[serde(default)]
    prerelease: bool,
    #[serde(default)]
    draft: bool,
    #[serde(default)]
    assets: Vec<RawAsset>,
}

#[derive(Deserialize)]
struct RawAsset {
    name: String,
    browser_download_url: String,
    size: u64,
    #[serde(default)]
    digest: Option<String>,
}

fn web_url_allowed(url: &str, allow_local_http: bool) -> bool {
    if url.starts_with("https://") {
        return true;
    }
    allow_local_http
        && (url.starts_with("http://127.0.0.1:") || url.starts_with("http://localhost:"))
}

/// 读取 `sha256:<64 hex>` 的 GitHub Release asset digest。
pub fn parse_sha256_digest(digest: &str) -> Option<String> {
    let (algo, hex) = digest.trim().split_once(':')?;
    if algo.eq_ignore_ascii_case("sha256")
        && hex.len() == 64
        && hex.bytes().all(|b| b.is_ascii_hexdigit())
    {
        Some(hex.to_ascii_lowercase())
    } else {
        None
    }
}

fn install_asset_from(assets: &[RawAsset]) -> Option<InstallAsset> {
    let asset = assets
        .iter()
        .find(|asset| asset.name.eq_ignore_ascii_case(RELEASE_ASSET_NAME))?;
    let sha256 = parse_sha256_digest(asset.digest.as_deref()?)?;
    if !web_url_allowed(&asset.browser_download_url, true)
        || !(MIN_UPDATE_BYTES..=MAX_UPDATE_BYTES).contains(&asset.size)
    {
        return None;
    }
    Some(InstallAsset {
        name: asset.name.clone(),
        url: asset.browser_download_url.clone(),
        size: asset.size,
        sha256,
    })
}

pub fn parse_tag_version(tag: &str) -> Result<Version, String> {
    let raw = tag.trim();
    let raw = raw
        .strip_prefix('v')
        .or_else(|| raw.strip_prefix('V'))
        .unwrap_or(raw);
    Version::parse(raw).map_err(|e| format!("无法解析 Release 版本号 {tag:?}：{e}"))
}

/// 解析 GitHub `/releases/latest` 的 JSON 并与当前版本比较。纯函数，便于测试。
pub fn evaluate_release_json(raw: &str, current_version: &str) -> Result<ReleaseCheck, String> {
    let release: RawRelease = serde_json::from_str(raw).map_err(|e| format!("Release JSON 解析失败：{e}"))?;
    if release.draft || release.prerelease {
        return Err("该 Release 是草稿或预发布版，不作为稳定更新渠道".into());
    }
    let current = Version::parse(current_version)
        .map_err(|e| format!("当前版本号 {current_version:?} 非法：{e}"))?;
    let version = parse_tag_version(&release.tag_name)?;
    let tag = release.tag_name.trim().to_string();
    let title = release
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&tag)
        .to_string();
    let notes = release
        .body
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("该版本没有填写更新说明。")
        .to_string();
    let release_url = if web_url_allowed(&release.html_url, true) {
        release.html_url.clone()
    } else {
        RELEASES_URL.to_string()
    };
    let info = ReleaseInfo {
        tag,
        version: version.clone(),
        title,
        notes,
        release_url,
        published_at: release
            .published_at
            .clone()
            .unwrap_or_else(|| "发布时间未提供".into()),
        install: install_asset_from(&release.assets),
    };
    if version > current {
        Ok(ReleaseCheck::Available(info))
    } else {
        Ok(ReleaseCheck::UpToDate(info))
    }
}

fn read_limited(mut reader: impl Read, limit: u64, what: &str) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    reader
        .by_ref()
        .take(limit + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("读取{what}失败：{e}"))?;
    if out.len() as u64 > limit {
        return Err(format!("{what}超过上限 {limit} 字节"));
    }
    Ok(out)
}

fn github_agent(timeout_secs: u64) -> ureq::Agent {
    ureq::builder()
        .timeout(Duration::from_secs(timeout_secs))
        .user_agent(concat!("Field75HE-Console/", env!("CARGO_PKG_VERSION")))
        .build()
}

fn fetch_api_from(url: &str, current_version: &str) -> Result<ReleaseCheck, String> {
    let agent = github_agent(20);
    let response = match agent
        .get(url)
        .set("Accept", "application/vnd.github+json")
        .set("X-GitHub-Api-Version", "2022-11-28")
        .set("Connection", "close")
        .call()
    {
        Ok(response) => response,
        Err(ureq::Error::Status(404, _)) => return Err("GitHub API 尚无公开正式版 (HTTP 404)".into()),
        Err(ureq::Error::Status(code, response)) => {
            let raw = read_limited(response.into_reader(), 2048, "错误响应").unwrap_or_default();
            let raw = String::from_utf8_lossy(&raw);
            let detail = serde_json::from_str::<serde_json::Value>(&raw)
                .ok()
                .and_then(|value| value.get("message").and_then(|m| m.as_str()).map(str::to_string))
                .unwrap_or_else(|| raw.trim().chars().take(140).collect());
            #[cfg(debug_assertions)]
            eprintln!("[update] GitHub API HTTP {code}: {detail}");
            return Err(format!("GitHub API HTTP {code}：{detail}"));
        }
        Err(e) => return Err(format!("无法连接 GitHub API：{e}")),
    };
    let raw = read_limited(response.into_reader(), MAX_RELEASE_JSON, "Release 响应")?;
    let raw = String::from_utf8(raw).map_err(|_| "Release 响应不是 UTF-8".to_string())?;
    evaluate_release_json(&raw, current_version)
}

fn decode_entities(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(pos) = rest.find('&') {
        out.push_str(&rest[..pos]);
        let after = &rest[pos + 1..];
        let Some(semi) = after.find(';').filter(|index| *index <= 12) else {
            out.push('&');
            rest = after;
            continue;
        };
        let entity = &after[..semi];
        let replacement = match entity {
            "lt" => Some('<'),
            "gt" => Some('>'),
            "amp" => Some('&'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            "nbsp" => Some(' '),
            _ if entity.starts_with("#x") || entity.starts_with("#X") => {
                u32::from_str_radix(&entity[2..], 16).ok().and_then(char::from_u32)
            }
            _ if entity.starts_with('#') => {
                entity[1..].parse::<u32>().ok().and_then(char::from_u32)
            }
            _ => None,
        };
        if let Some(ch) = replacement {
            out.push(ch);
            rest = &after[semi + 1..];
        } else {
            out.push('&');
            rest = after;
        }
    }
    out.push_str(rest);
    out
}

fn xml_tag_inner<'a>(source: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}");
    let start = source.find(&open)?;
    let content_start = source[start..].find('>')? + start + 1;
    let close = format!("</{tag}>");
    let content_end = source[content_start..].find(&close)? + content_start;
    Some(&source[content_start..content_end])
}

fn atom_content_to_text(html: &str) -> String {
    // GitHub 的 releases.atom <content> 是转义后的 HTML；去掉标签并保留块级换行。
    let mut text = html.to_string();
    for (from, to) in [
        ("</h1>", "\n\n"),
        ("</h2>", "\n\n"),
        ("</h3>", "\n\n"),
        ("</p>", "\n"),
        ("</li>", "\n"),
        ("</tr>", "\n"),
        ("</blockquote>", "\n"),
        ("<li>", "\n- "),
        ("<br>", "\n"),
        ("<br/>", "\n"),
        ("<br />", "\n"),
        ("</td>", " "),
        ("</th>", " "),
    ] {
        text = text.replace(from, to);
    }
    let mut plain = String::with_capacity(text.len());
    let mut in_tag = false;
    for ch in text.chars() {
        match ch {
            '<' => in_tag = true,
            '>' if in_tag => in_tag = false,
            _ if !in_tag => plain.push(ch),
            _ => {}
        }
    }
    decode_entities(&plain)
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// 解析 GitHub Releases 的 Atom feed；取第一条正式版（跳过 semver 预发布），不消耗 API 限额。
pub fn parse_atom_release(feed: &str, current_version: &str) -> Result<ReleaseCheck, String> {
    let current = Version::parse(current_version)
        .map_err(|e| format!("当前版本号 {current_version:?} 非法：{e}"))?;
    let mut rest = feed;
    while let Some(start) = rest.find("<entry>") {
        let after = &rest[start + "<entry>".len()..];
        let Some(end) = after.find("</entry>") else { break };
        let entry = &after[..end];
        rest = &after[end + "</entry>".len()..];
        let Some(link_tag) = entry.find("<link").and_then(|at| {
            let tail = &entry[at..];
            let end = tail.find('>')? + 1;
            Some(&tail[..end])
        }) else {
            continue;
        };
        let Some(href) = link_tag.split("href=\"").nth(1).and_then(|s| s.split('"').next()) else {
            continue;
        };
        let Some(tag) = href.rsplit('/').next().filter(|s| !s.is_empty()) else {
            continue;
        };
        let Ok(version) = parse_tag_version(tag) else { continue };
        if !version.pre.is_empty() {
            continue;
        }
        let title = xml_tag_inner(entry, "title")
            .map(decode_entities)
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| tag.to_string());
        let published_at = xml_tag_inner(entry, "updated")
            .map(|s| s.trim().to_string())
            .unwrap_or_else(|| "发布时间未提供".into());
        let notes = xml_tag_inner(entry, "content")
            .map(decode_entities)
            .map(|html| atom_content_to_text(&html))
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| "该版本没有填写更新说明。".into());
        let info = ReleaseInfo {
            tag: tag.to_string(),
            version: version.clone(),
            title,
            notes,
            release_url: format!("{}/tag/{tag}", RELEASES_URL),
            published_at,
            install: None,
        };
        return Ok(if version > current {
            ReleaseCheck::Available(info)
        } else {
            ReleaseCheck::UpToDate(info)
        });
    }
    Err("Releases Feed 里没有可用的正式版条目".into())
}

fn parse_checksum_for(text: &str, filename: &str) -> Option<String> {
    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(hash) = fields.next() else { continue };
        let Some(name) = fields.next() else { continue };
        let name = name.trim_start_matches('*').rsplit(['/', '\\']).next().unwrap_or("");
        if name.eq_ignore_ascii_case(filename) && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Some(hash.to_ascii_lowercase());
        }
    }
    None
}

fn fallback_checksum_asset(tag: &str) -> Option<InstallAsset> {
    if tag.is_empty()
        || tag.len() > 64
        || !tag.chars().all(|ch| ch.is_ascii_alphanumeric() || "._+-".contains(ch))
    {
        return None;
    }
    let sums_url = format!("{}/download/{tag}/SHA256SUMS.txt", RELEASES_URL);
    let response = github_agent(15).get(&sums_url).set("Connection", "close").call().ok()?;
    let bytes = read_limited(response.into_reader(), 256 * 1024, "SHA256SUMS.txt").ok()?;
    let text = String::from_utf8(bytes).ok()?;
    let sha256 = parse_checksum_for(&text, RELEASE_ASSET_NAME)?;
    Some(InstallAsset {
        name: RELEASE_ASSET_NAME.into(),
        url: format!("{}/download/{tag}/{RELEASE_ASSET_NAME}", RELEASES_URL),
        size: 0,
        sha256,
    })
}

fn fetch_atom_fallback(current_version: &str) -> Result<ReleaseCheck, String> {
    let response = github_agent(20)
        .get(ATOM_RELEASES_URL)
        .set("Accept", "application/atom+xml, application/xml;q=0.9, */*;q=0.5")
        .set("Connection", "close")
        .call()
        .map_err(|e| match e {
            ureq::Error::Status(code, _) => format!("Releases Feed HTTP {code}"),
            other => format!("无法连接 Releases Feed：{other}"),
        })?;
    let raw = read_limited(response.into_reader(), 2 * 1024 * 1024, "Releases Feed")?;
    let raw = String::from_utf8(raw).map_err(|_| "Releases Feed 不是 UTF-8".to_string())?;
    let mut check = parse_atom_release(&raw, current_version)?;
    if check.is_available() {
        let tag = check.release().tag.clone();
        if let Some(asset) = fallback_checksum_asset(&tag) {
            match &mut check {
                ReleaseCheck::Available(info) => info.install = Some(asset),
                ReleaseCheck::UpToDate(_) => {}
            }
        }
    }
    Ok(check)
}

/// 后台线程调用：优先 GitHub API（有资产 digest），匿名限流 / 网络失败时退回公开 Releases Feed。
pub fn fetch_latest(current_version: &str) -> Result<ReleaseCheck, String> {
    if let Ok(raw) = std::env::var("FIELD75_UPDATE_API") {
        let url = raw.trim();
        if !url.is_empty() {
            if !web_url_allowed(url, true) {
                return Err("FIELD75_UPDATE_API 只允许 https:// 或本机 http://127.0.0.1 / localhost 测试地址".into());
            }
            return fetch_api_from(url, current_version);
        }
    }
    match fetch_api_from(API_LATEST_URL, current_version) {
        Ok(check) => Ok(check),
        Err(api_error) => match fetch_atom_fallback(current_version) {
            Ok(check) => {
                #[cfg(debug_assertions)]
                eprintln!("[update] API unavailable ({api_error}); using Releases Feed fallback");
                Ok(check)
            }
            Err(feed_error) => Err(format!("GitHub API：{api_error}；备用 Releases Feed：{feed_error}")),
        },
    }
}

#[cfg(test)]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    digest.iter().map(|b| format!("{b:02x}")).collect()
}

/// 流式计算文件 SHA-256（hex 小写）。
pub fn file_sha256(path: &Path) -> Result<String, String> {
    let mut file = File::open(path).map_err(|e| format!("无法打开待校验文件：{e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf).map_err(|e| format!("读取待校验文件失败：{e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    Ok(digest.iter().map(|b| format!("{b:02x}")).collect())
}

pub fn update_staged_path(current_exe: &Path) -> Result<PathBuf, String> {
    let mut name = current_exe
        .file_name()
        .ok_or_else(|| "当前可执行文件路径没有文件名".to_string())?
        .to_os_string();
    name.push(".update");
    Ok(current_exe.with_file_name(name))
}

fn looks_like_windows_exe(path: &Path) -> Result<bool, String> {
    let mut file = File::open(path).map_err(|e| format!("无法打开下载文件：{e}"))?;
    let mut magic = [0u8; 2];
    file.read_exact(&mut magic)
        .map_err(|e| format!("下载文件过短，无法读取 PE 头：{e}"))?;
    Ok(&magic == b"MZ")
}

/// 下载更新 EXE 到当前程序旁边的 `.update` 暂存文件，校验大小 / SHA-256 / PE 头。
/// 任何一步失败都会删除部分文件，不触碰正在运行的原 EXE。
pub fn download_and_verify(
    asset: &InstallAsset,
    dest: &Path,
    mut progress: impl FnMut(u64, u64),
) -> Result<(String, u64), String> {
    if !web_url_allowed(&asset.url, true) {
        return Err("更新下载地址不是 https（或本机测试地址），拒绝下载".into());
    }
    if asset.size != 0 && !(MIN_UPDATE_BYTES..=MAX_UPDATE_BYTES).contains(&asset.size) {
        return Err(format!("更新包大小异常：{} 字节", asset.size));
    }
    if parse_sha256_digest(&format!("sha256:{}", asset.sha256)).is_none() {
        return Err("更新包缺少有效的 SHA-256 摘要".into());
    }
    let result = (|| -> Result<(), String> {
        let agent = ureq::builder()
            .timeout(Duration::from_secs(180))
            .user_agent(concat!("Field75HE-Console/", env!("CARGO_PKG_VERSION")))
            .build();
        let response = match agent.get(&asset.url).call() {
            Ok(response) => response,
            Err(ureq::Error::Status(code, _)) => return Err(format!("下载更新返回 HTTP {code}")),
            Err(e) => return Err(format!("下载更新失败：{e}")),
        };
        let total = response
            .header("Content-Length")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(asset.size);
        let file = File::create(dest).map_err(|e| format!("无法在程序目录写入更新文件：{e}"))?;
        let mut writer = BufWriter::new(file);
        let mut reader = response.into_reader();
        let mut hasher = Sha256::new();
        let mut buf = [0u8; 64 * 1024];
        let mut got = 0u64;
        progress(0, total);
        loop {
            let n = reader.read(&mut buf).map_err(|e| format!("读取更新数据失败：{e}"))?;
            if n == 0 {
                break;
            }
            got = got.checked_add(n as u64).ok_or("更新包大小溢出")?;
            if (asset.size != 0 && got > asset.size) || got > MAX_UPDATE_BYTES {
                return Err(format!(
                    "更新包超过{}上限，已中止",
                    if asset.size != 0 { format!("发布标注的 {} 字节", asset.size) } else { format!(" {} 字节", MAX_UPDATE_BYTES) }
                ));
            }
            writer
                .write_all(&buf[..n])
                .map_err(|e| format!("写入更新文件失败（磁盘空间 / 权限）：{e}"))?;
            hasher.update(&buf[..n]);
            progress(got, total);
        }
        writer.flush().map_err(|e| format!("刷新更新文件失败：{e}"))?;
        if got < MIN_UPDATE_BYTES {
            return Err(format!("更新包过短（{got} 字节），已拒绝安装"));
        }
        if asset.size != 0 && got != asset.size {
            return Err(format!("更新包长度不符：下载 {got} 字节，Release 标注 {} 字节", asset.size));
        }
        let digest: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if digest != asset.sha256 {
            return Err(format!("更新包 SHA-256 不匹配，已拒绝安装（得到 {digest}）"));
        }
        Ok(())
    })();
    if let Err(e) = result {
        let _ = fs::remove_file(dest);
        return Err(e);
    }
    if !looks_like_windows_exe(dest)? {
        let _ = fs::remove_file(dest);
        return Err("下载内容不是 Windows PE 可执行文件，已拒绝安装".into());
    }
    Ok((asset.sha256.clone(), fs::metadata(dest).map(|meta| meta.len()).unwrap_or(0)))
}

/// 重新核对暂存文件，防止下载完成后到点击安装之间被替换。
pub fn verify_staged_file(path: &Path, expected_sha256: &str) -> Result<(), String> {
    if !path.is_file() {
        return Err("更新暂存文件不存在，请重新下载".into());
    }
    let got = file_sha256(path)?;
    if got != expected_sha256 {
        return Err("更新暂存文件校验失败，请重新下载".into());
    }
    if !looks_like_windows_exe(path)? {
        return Err("更新暂存文件不是可执行程序，请重新下载".into());
    }
    Ok(())
}

fn ps_literal(value: &str) -> String {
    format!("'{}'", value.replace('\'', "''"))
}

/// 生成延迟替换脚本：先等旧 PID 退出，保留 `.old` 备份，再替换并启动。
/// 路径全部经 PowerShell 单引号字面量转义，不把更新说明或远端文本拼入脚本。
fn build_install_script(
    current_exe: &Path,
    staged: &Path,
    old_pid: u32,
    log_path: &Path,
    launch_after: bool,
) -> String {
    let target = ps_literal(&current_exe.to_string_lossy());
    let staged = ps_literal(&staged.to_string_lossy());
    let log = ps_literal(&log_path.to_string_lossy());
    let launch = if launch_after { "$true" } else { "$false" };
    [
        "$ErrorActionPreference = 'Stop'".to_string(),
        format!("$target = {target}"),
        format!("$staged = {staged}"),
        format!("$log = {log}"),
        "$backup = $target + '.old'".to_string(),
        format!("$oldProcessId = {old_pid}"),
        format!("$launch = {launch}"),
        "try {".to_string(),
        "    $deadline = (Get-Date).AddSeconds(30)".to_string(),
        "    while ((Get-Process -Id $oldProcessId -ErrorAction SilentlyContinue) -and ((Get-Date) -lt $deadline)) { Start-Sleep -Milliseconds 100 }".to_string(),
        "    if (Get-Process -Id $oldProcessId -ErrorAction SilentlyContinue) { throw 'old process did not exit within 30s' }".to_string(),
        "    Start-Sleep -Milliseconds 250".to_string(),
        "    Copy-Item -LiteralPath $target -Destination $backup -Force".to_string(),
        "    try {".to_string(),
        "        Copy-Item -LiteralPath $staged -Destination $target -Force".to_string(),
        "        Remove-Item -LiteralPath $staged -Force -ErrorAction SilentlyContinue".to_string(),
        "    } catch {".to_string(),
        "        try { Copy-Item -LiteralPath $backup -Destination $target -Force } catch { }".to_string(),
        "        throw".to_string(),
        "    }".to_string(),
        "    if ($launch) { Start-Process -FilePath $target | Out-Null }".to_string(),
        "    Remove-Item -LiteralPath $log -Force -ErrorAction SilentlyContinue".to_string(),
        "} catch {".to_string(),
        "    try { $_.Exception.Message | Set-Content -LiteralPath $log -Encoding UTF8 } catch { }".to_string(),
        "}".to_string(),
        "exit 0".to_string(),
    ]
    .join("\n")
}

fn encode_ps_command(script: &str) -> String {
    let utf16: Vec<u8> = script
        .encode_utf16()
        .flat_map(|unit| unit.to_le_bytes())
        .collect();
    base64::engine::general_purpose::STANDARD.encode(utf16)
}

/// 启动隐藏的 PowerShell 安装助手，然后调用方应立刻正常退出应用。
/// 助手等待本 PID 退出，备份当前 EXE 为 `.old`，替换失败会回滚，成功后启动新版本。
pub fn spawn_install_helper(current_exe: &Path, staged: &Path) -> Result<PathBuf, String> {
    if !current_exe.is_file() {
        return Err("当前可执行文件路径不存在".into());
    }
    let log_path = std::env::temp_dir().join("Field75HE-update-error.log");
    let script = build_install_script(current_exe, staged, std::process::id(), &log_path, true);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP。PowerShell 5.1 的 -EncodedCommand
        // 使用 UTF-16LE，能安全处理中文 / 空格 / 引号路径，不经过 shell 文本拼接。
        Command::new("powershell.exe")
            .args([
                "-NoLogo",
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-EncodedCommand",
                &encode_ps_command(&script),
            ])
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .creation_flags(0x0800_0000 | 0x0000_0200)
            .spawn()
            .map_err(|e| format!("无法启动安装助手：{e}"))?;
        Ok(log_path)
    }
    #[cfg(not(windows))]
    {
        let _ = (script, &log_path);
        Err("应用自动更新仅支持 Windows".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vector_and_digest_shape() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        let good = format!("sha256:{}", "AB".repeat(32));
        assert_eq!(parse_sha256_digest(&good).unwrap(), "ab".repeat(32));
        assert!(parse_sha256_digest("sha512:abc").is_none());
        assert!(parse_sha256_digest("sha256:abc").is_none());
        assert!(parse_sha256_digest(&format!("sha256:{}", "zz".repeat(32))).is_none());
    }

    #[test]
    fn tag_version_parsing_is_strict_but_accepts_v_prefix() {
        assert_eq!(parse_tag_version("v0.2.0").unwrap(), Version::new(0, 2, 0));
        assert_eq!(parse_tag_version("1.2.3-rc.1").unwrap().to_string(), "1.2.3-rc.1");
        assert!(parse_tag_version("release-0.2.0").is_err());
        assert!(parse_tag_version("v0.2").is_err());
        assert!(parse_tag_version("").is_err());
    }

    fn sample_value(tag: &str, digest: &str) -> serde_json::Value {
        serde_json::json!({
            "tag_name": tag,
            "name": format!("Field75 HE Console {tag}"),
            "html_url": format!("https://github.com/qingkong9579/nuphy-field75-he-console/releases/tag/{tag}"),
            "body": "## 更新\n- 新功能 **预览**",
            "published_at": "2026-12-27T00:00:00Z",
            "prerelease": false,
            "draft": false,
            "assets": [
                {
                    "name": format!("Field75HE-{tag}-windows-x64.zip"),
                    "browser_download_url": "https://example.invalid/a.zip",
                    "size": 24_000_000,
                    "digest": format!("sha256:{digest}")
                },
                {
                    "name": "Field75HE.exe",
                    "browser_download_url": format!("https://github.com/qingkong9579/nuphy-field75-he-console/releases/download/{tag}/Field75HE.exe"),
                    "size": 53_093_376,
                    "digest": format!("sha256:{digest}")
                }
            ]
        })
    }

    fn sample_json(tag: &str, digest: &str) -> String {
        sample_value(tag, digest).to_string()
    }

    #[test]
    fn semver_comparison_distinguishes_newer_same_older_and_rejects_prerelease() {
        let digest = "ab".repeat(32);
        // Older local than remote → update available; picks EXE asset with verified digest.
        let check = evaluate_release_json(&sample_json("v0.2.0", &digest), "0.1.0").unwrap();
        assert!(check.is_available());
        let info = check.release();
        assert_eq!(info.version, Version::new(0, 2, 0));
        assert_eq!(info.title, "Field75 HE Console v0.2.0");
        let asset = info.install.as_ref().expect("可自动安装的 EXE");
        assert_eq!(asset.name, "Field75HE.exe");
        assert_eq!(asset.sha256, digest);
        assert_eq!(asset.size, 53_093_376);

        // Same or local newer: up to date, not a downgrade.
        assert!(!evaluate_release_json(&sample_json("v0.1.0", &digest), "0.1.0").unwrap().is_available());
        assert!(!evaluate_release_json(&sample_json("v0.1.0", &digest), "0.2.0").unwrap().is_available());
        assert!(evaluate_release_json(&sample_json("v0.10.0", &digest), "0.2.0").unwrap().is_available());

        // Pre-release / draft not offered as stable update.
        let mut prerelease = sample_value("v0.3.0", &digest);
        prerelease["prerelease"] = true.into();
        assert!(evaluate_release_json(&prerelease.to_string(), "0.1.0").is_err());
        let mut draft = sample_value("v0.3.0", &digest);
        draft["draft"] = true.into();
        assert!(evaluate_release_json(&draft.to_string(), "0.1.0").is_err());
    }

    #[test]
    fn missing_or_invalid_digest_keeps_update_but_disables_auto_install() {
        // Digest missing → manual release-page download only.
        let no_digest = sample_json("v0.2.0", &"ab".repeat(32)).replace(&format!("\"sha256:{}\"", "ab".repeat(32)), "null");
        let check = evaluate_release_json(&no_digest, "0.1.0").unwrap();
        assert!(check.is_available());
        assert!(check.release().install.is_none());
        // Non-https or missing digest on the EXE asset cannot be auto-installed.
        let bad = sample_json("v0.2.0", &"ab".repeat(32)).replace("https://github.com/qingkong9579/nuphy-field75-he-console/releases/download/v0.2.0/Field75HE.exe", "http://example.invalid/Field75HE.exe");
        assert!(evaluate_release_json(&bad, "0.1.0").unwrap().release().install.is_none());
    }

    #[test]
    fn atom_feed_fallback_skips_prerelease_and_decodes_notes() {
        let feed = r##"<?xml version="1.0"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <entry>
    <updated>2027-01-02T00:00:00Z</updated>
    <link rel="alternate" type="text/html" href="https://github.com/qingkong9579/nuphy-field75-he-console/releases/tag/v0.3.0-rc.1"/>
    <title>Release candidate</title><content type="html">preview only</content>
  </entry>
  <entry>
    <id>tag:github.com,2008:Repository/1/v0.2.0</id>
    <updated>2027-01-01T00:00:00Z</updated>
    <link rel="alternate" type="text/html" href="https://github.com/qingkong9579/nuphy-field75-he-console/releases/tag/v0.2.0"/>
    <title>Field75 HE Console v0.2.0 &amp; up</title>
    <content type="html">&lt;h2&gt;Highlights&lt;/h2&gt;
&lt;ul&gt;
&lt;li&gt;&lt;strong&gt;Cloud thumbnails&lt;/strong&gt; &amp;amp; updates&lt;/li&gt;
&lt;li&gt;Faster install&lt;/li&gt;
&lt;/ul&gt;</content>
  </entry>
</feed>"##;
        let check = parse_atom_release(feed, "0.1.0").unwrap();
        assert!(check.is_available());
        let info = check.release();
        assert_eq!(info.tag, "v0.2.0");
        assert_eq!(info.title, "Field75 HE Console v0.2.0 & up");
        assert_eq!(info.published_at, "2027-01-01T00:00:00Z");
        assert!(info.release_url.ends_with("/releases/tag/v0.2.0"));
        assert!(info.notes.contains("Highlights"), "notes={:?}", info.notes);
        assert!(info.notes.contains("- Cloud thumbnails & updates"), "notes={:?}", info.notes);
        assert!(info.notes.contains("- Faster install"), "notes={:?}", info.notes);
        assert!(info.install.is_none(), "Feed 本身不含资产；由校验文件通道补充");
        assert!(!parse_atom_release(feed, "0.2.0").unwrap().is_available());
        assert!(parse_atom_release("<feed></feed>", "0.1.0").is_err());
    }

    #[test]
    fn checksum_manifest_finds_named_asset() {
        let manifest = "\
4738599824d3122472fbc9072a56cc2d848b4187565255610fd02d5c90e1fa6c  Field75HE-v0.1.0-windows-x64.zip\r\n\
e587ff2ce6ba0055a3bbaa20a992decc3ccf2d1352f9e001daa914179ffae0cc *dist/Field75HE.exe\r\n";
        assert_eq!(
            parse_checksum_for(manifest, "Field75HE.exe").unwrap(),
            "e587ff2ce6ba0055a3bbaa20a992decc3ccf2d1352f9e001daa914179ffae0cc"
        );
        assert_eq!(
            parse_checksum_for(manifest, "Field75HE-v0.1.0-windows-x64.zip").unwrap(),
            "4738599824d3122472fbc9072a56cc2d848b4187565255610fd02d5c90e1fa6c"
        );
        assert!(parse_checksum_for(manifest, "README.md").is_none());
        let malformed = "abc  Field75HE.exe\n";
        assert!(parse_checksum_for(malformed, "Field75HE.exe").is_none());
    }

    #[test]
    fn install_script_quotes_paths_and_preserves_rollback_steps() {
        let script = build_install_script(
            Path::new(r"C:\Users\O'Brien\Field75HE.exe"),
            Path::new(r"C:\Users\O'Brien\Field75HE.exe.update"),
            1234,
            Path::new(r"C:\Temp\Field75HE-update-error.log"),
            true,
        );
        assert!(script.contains(r"$target = 'C:\Users\O''Brien\Field75HE.exe'"));
        assert!(script.contains(r"$staged = 'C:\Users\O''Brien\Field75HE.exe.update'"));
        assert!(script.contains("$oldProcessId = 1234"));
        assert!(script.contains("$backup = $target + '.old'"));
        assert!(script.contains("Copy-Item -LiteralPath $target -Destination $backup -Force"));
        assert!(script.contains("Copy-Item -LiteralPath $staged -Destination $target -Force"));
        assert!(script.contains("if ($launch) { Start-Process -FilePath $target | Out-Null }"));
        assert!(script.contains("$launch = $true"));
        // Round-tripped encoded command is valid UTF-16LE PowerShell text.
        let decoded = base64::engine::general_purpose::STANDARD
            .decode(encode_ps_command(&script))
            .unwrap();
        let text = String::from_utf16(&decoded.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).unwrap();
        assert_eq!(text, script);
    }

    #[cfg(windows)]
    #[test]
    fn install_script_replaces_backs_up_and_rolls_forward_in_isolated_temp_dir() {
        // 与项目其它测试一致，用工作区的 target 目录而不是系统 TEMP（受管环境可能限制 TEMP 写入）。
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("updater-script-test");
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let target = dir.join("Field75HE.exe");
        let staged = dir.join("Field75HE.exe.update");
        let log = dir.join("error.log");
        fs::write(&target, b"old-build").unwrap();
        fs::write(&staged, b"new-build").unwrap();
        // 不存在的 PID（在 PowerShell Int32 范围内、远高于实际进程号）直接通过等待；
        // launch_after=false 防止测试真的启动程序。
        let script = build_install_script(&target, &staged, 2_000_000_000, &log, false);
        let status = Command::new("powershell.exe")
            .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-EncodedCommand", &encode_ps_command(&script)])
            .status()
            .expect("run powershell helper");
        assert!(status.success());
        assert_eq!(fs::read(&target).unwrap(), b"new-build", "目标应换成新版本");
        assert_eq!(fs::read(dir.join("Field75HE.exe.old")).unwrap(), b"old-build", "必须留下备份");
        assert!(!staged.exists(), "暂存文件应已移入目标");
        assert!(!log.exists(), "成功时不应写错误日志");
        let _ = fs::remove_dir_all(&dir);
    }
}
