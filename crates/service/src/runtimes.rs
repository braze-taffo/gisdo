//! ArcGIS 运行时发现。
//!
//! 候选顺序：用户在设置里填写的路径 → Windows 注册表（ESRI/ArcGISPro 与
//! Desktop10.x）→ 安装惯例路径扫描（C:\Python27\ArcGIS*、Pro/GeoScene 的
//! conda env 目录、用户克隆的 env）。同一解释器按小写去重。

use std::path::{Path, PathBuf};

use gisdo_domain::RuntimeKind;

/// 返回去重后的候选 Python 解释器路径，按可信度排序（设置 > 注册表 > 扫描）。
pub fn candidate_paths(modern_python: &str, arcmap_python: &str) -> Vec<(RuntimeKind, PathBuf)> {
    let mut candidates: Vec<(RuntimeKind, PathBuf)> = Vec::new();
    let mut push = |kind: RuntimeKind, path: PathBuf| {
        if path.is_file()
            && !candidates.iter().any(|(existing_kind, existing)| {
                *existing_kind == kind
                    && existing.to_string_lossy().to_lowercase()
                        == path.to_string_lossy().to_lowercase()
            })
        {
            candidates.push((kind, path));
        }
    };
    for (kind, configured) in [
        (RuntimeKind::Pro, modern_python),
        (RuntimeKind::Arcmap, arcmap_python),
    ] {
        if !configured.trim().is_empty() {
            push(kind, PathBuf::from(configured));
        }
    }
    for (kind, path) in registry_candidates() {
        push(kind, path);
    }
    for (kind, path) in scan_candidates() {
        push(kind, path);
    }
    candidates
}

#[cfg(windows)]
fn registry_candidates() -> Vec<(RuntimeKind, PathBuf)> {
    use winreg::RegKey;
    use winreg::enums::{HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_32KEY};

    let mut found = Vec::new();
    let hklm = RegKey::predef(HKEY_LOCAL_MACHINE);
    // ArcGIS Pro / GeoScene Pro（64 位）安装时写入 PythonExePath。
    for subkey in [
        "SOFTWARE\\ESRI\\ArcGISPro",
        "SOFTWARE\\GeoScene\\GeoScenePro",
    ] {
        if let Ok(pro) = hklm.open_subkey(subkey)
            && let Ok(path) = pro.get_value::<String, _>("PythonExePath")
        {
            found.push((RuntimeKind::Pro, PathBuf::from(path)));
        }
    }
    // ArcGIS Desktop 10.x 是 32 位安装，注册表在 WOW6432Node 下；
    // 标准 Python 路径位于 Python10.x\PythonDir，同时兼容 Desktop10.x\PythonExePath。
    if let Ok(esri) = hklm.open_subkey_with_flags("SOFTWARE\\ESRI", KEY_READ | KEY_WOW64_32KEY) {
        let mut pythons: Vec<(String, String)> = esri
            .enum_keys()
            .flatten()
            .filter(|name| name.starts_with("Python10."))
            .map(|name| (name.clone(), name))
            .collect();
        pythons.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, name) in pythons {
            if let Ok(py_key) = esri.open_subkey(&name)
                && let Ok(dir) = py_key.get_value::<String, _>("PythonDir")
            {
                let base = PathBuf::from(dir);
                let version_suffix = name.strip_prefix("Python").unwrap_or("");
                let direct = base.join("python.exe");
                let arcgis_dir = base
                    .join(format!("ArcGIS{version_suffix}"))
                    .join("python.exe");
                let arcgis_x64 = base
                    .join(format!("ArcGISx64{version_suffix}"))
                    .join("python.exe");
                for candidate in [arcgis_x64, arcgis_dir, direct] {
                    if candidate.is_file() {
                        found.push((RuntimeKind::Arcmap, candidate));
                    }
                }
            }
        }
        let mut desktops: Vec<(String, String)> = esri
            .enum_keys()
            .flatten()
            .filter(|name| name.starts_with("Desktop10."))
            .map(|name| (name.clone(), name))
            .collect();
        desktops.sort_by(|a, b| b.0.cmp(&a.0));
        for (_, name) in desktops {
            if let Ok(desktop) = esri.open_subkey(&name)
                && let Ok(path) = desktop.get_value::<String, _>("PythonExePath")
            {
                found.push((RuntimeKind::Arcmap, PathBuf::from(path)));
            }
        }
    }
    found
}

#[cfg(not(windows))]
fn registry_candidates() -> Vec<(RuntimeKind, PathBuf)> {
    Vec::new()
}

/// 按 Windows 安装惯例扫描：默认安装根、全部 ArcGIS Desktop 版本目录、
/// Pro/GeoScene 自带与用户克隆的 conda env。
fn scan_candidates() -> Vec<(RuntimeKind, PathBuf)> {
    let mut found: Vec<(RuntimeKind, PathBuf)> = Vec::new();
    // glob 模式必须用正斜杠（glob crate 把反斜杠当转义符）。
    for pattern in [
        "C:/Program Files/ArcGIS/Pro/bin/Python/envs/*/python.exe",
        "C:/Program Files/GeoScene/Pro/bin/Python/envs/*/python.exe",
        "C:/Python27/ArcGIS*/python.exe",
    ] {
        let kind = if pattern.contains("Python27") {
            RuntimeKind::Arcmap
        } else {
            RuntimeKind::Pro
        };
        let mut matches: Vec<PathBuf> = glob::glob(pattern)
            .into_iter()
            .flatten()
            .filter_map(|entry| entry.ok())
            // glob 按模式里的正斜杠拼路径；用 Components 重建统一为反斜杠，
            // 否则与设置路径的小写去重比较对不上。
            .map(|path| path.components().collect::<PathBuf>())
            .collect();
        if kind == RuntimeKind::Arcmap {
            // 版本号降序，10.8 优先于 10.3。
            matches.sort_by(|a, b| b.as_os_str().cmp(a.as_os_str()));
        } else {
            // 默认环境 arcgispro-py3 优先，用户克隆的环境跟随其后。
            matches.sort_by_key(|path| {
                !path
                    .parent()
                    .is_some_and(|env| env.file_name().is_some_and(|name| name == "arcgispro-py3"))
            });
        }
        found.extend(matches.into_iter().map(|path| (kind, path)));
    }
    if let Some(local) = std::env::var_os("LOCALAPPDATA") {
        let local = Path::new(&local);
        for vendor in ["ESRI", "GeoScene"] {
            for entry in std::fs::read_dir(local.join(vendor).join("conda").join("envs"))
                .into_iter()
                .flatten()
                .flatten()
            {
                let python = entry.path().join("python.exe");
                if python.is_file() {
                    found.push((RuntimeKind::Pro, python));
                }
            }
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn candidates_are_absolute_existing_and_deduplicated() {
        let candidates = candidate_paths("", "");
        let mut seen = std::collections::BTreeSet::new();
        for (kind, path) in candidates {
            assert!(path.is_absolute(), "{path:?}");
            assert!(path.is_file(), "{path:?}");
            assert!(
                !path.to_string_lossy().contains('/'),
                "路径应统一为反斜杠分隔：{path:?}"
            );
            let key = (format!("{kind:?}"), path.to_string_lossy().to_lowercase());
            assert!(seen.insert(key), "重复候选 {path:?}");
        }
    }

    #[test]
    fn configured_paths_win_over_discovery() {
        // 设置里的路径一定排最前；发现不到 GIS 时允许为空。
        let configured = candidate_paths(
            r"C:\Windows\System32\where.exe",
            r"C:\Windows\System32\where.exe",
        );
        assert!(
            configured.is_empty() || configured[0].1 == Path::new(r"C:\Windows\System32\where.exe")
        );
        for (kind, path) in configured {
            assert!(matches!(kind, RuntimeKind::Pro | RuntimeKind::Arcmap));
            assert!(path.is_file());
        }
    }
}
