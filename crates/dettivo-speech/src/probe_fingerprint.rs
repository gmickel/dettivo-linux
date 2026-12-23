//! Host hardware and Vulkan ICD/driver fingerprinting for `probe_cache`.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use dettivo_engine_proto::backend::ICD_DIRS;

pub(super) fn file_identity(path: &Path) -> String {
    let canonical = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    match fs::metadata(&canonical) {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            format!("{}:{}:{mtime}", canonical.display(), m.len())
        }
        Err(_) => canonical.display().to_string(),
    }
}

pub(super) fn cpu_model() -> String {
    fs::read_to_string("/proc/cpuinfo")
        .ok()
        .and_then(|s| {
            s.lines()
                .find(|l| l.starts_with("model name"))
                .and_then(|l| l.split_once(':'))
                .map(|(_, v)| v.trim().to_string())
        })
        .unwrap_or_else(|| "unknown".into())
}

/// Sorted PCI display controller vendor:device pairs plus any explicit
/// `GGML_VK_VISIBLE_DEVICES` mask.
pub(super) fn gpu_topology() -> String {
    let mut devs = Vec::new();
    if let Ok(entries) = fs::read_dir("/sys/bus/pci/devices") {
        for entry in entries.flatten() {
            let dir = entry.path();
            let class = fs::read_to_string(dir.join("class")).unwrap_or_default();
            if !class.trim().starts_with("0x03") {
                continue;
            }
            let vendor = fs::read_to_string(dir.join("vendor")).unwrap_or_default();
            let device = fs::read_to_string(dir.join("device")).unwrap_or_default();
            devs.push(format!("{}:{}", vendor.trim(), device.trim()));
        }
    }
    devs.sort();
    let visible = std::env::var("GGML_VK_VISIBLE_DEVICES").unwrap_or_default();
    format!("pci={};vk_visible={visible}", devs.join(","))
}

pub(super) fn driver_fingerprint_from_env() -> String {
    let override_env = std::env::var("VK_DRIVER_FILES")
        .ok()
        .filter(|v| !v.is_empty())
        .map(|v| ("VK_DRIVER_FILES", v))
        .or_else(|| {
            std::env::var("VK_ICD_FILENAMES")
                .ok()
                .filter(|v| !v.is_empty())
                .map(|v| ("VK_ICD_FILENAMES", v))
        });
    let add_drivers = std::env::var("VK_ADD_DRIVER_FILES")
        .ok()
        .filter(|v| !v.is_empty());
    let select = std::env::var("VK_LOADER_DRIVERS_SELECT")
        .ok()
        .filter(|v| !v.is_empty());
    let disable = std::env::var("VK_LOADER_DRIVERS_DISABLE")
        .ok()
        .filter(|v| !v.is_empty());
    let ld_library_path = std::env::var("LD_LIBRARY_PATH").ok();
    driver_fingerprint_with(
        override_env.as_ref().map(|(k, v)| (*k, v.as_str())),
        add_drivers.as_deref(),
        select.as_deref(),
        disable.as_deref(),
        &default_icd_dirs(),
        ld_library_path.as_deref(),
    )
}

fn default_icd_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    let mut push = |p: PathBuf| {
        if !dirs.contains(&p) {
            dirs.push(p);
        }
    };
    if let Ok(xdg_cfg) = std::env::var("XDG_CONFIG_HOME")
        && !xdg_cfg.is_empty()
    {
        push(PathBuf::from(xdg_cfg).join("vulkan/icd.d"));
    } else if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        push(PathBuf::from(home).join(".config/vulkan/icd.d"));
    }
    if let Ok(xdg_data) = std::env::var("XDG_DATA_HOME")
        && !xdg_data.is_empty()
    {
        push(PathBuf::from(xdg_data).join("vulkan/icd.d"));
    } else if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
    {
        push(PathBuf::from(home).join(".local/share/vulkan/icd.d"));
    }
    if let Ok(cfgs) = std::env::var("XDG_CONFIG_DIRS") {
        for raw in cfgs.split(':').filter(|s| !s.is_empty()) {
            push(PathBuf::from(raw).join("vulkan/icd.d"));
        }
    }
    push(PathBuf::from("/usr/local/etc/vulkan/icd.d"));
    push(PathBuf::from("/etc/vulkan/icd.d"));
    push(PathBuf::from("/usr/local/share/vulkan/icd.d"));
    if let Ok(datas) = std::env::var("XDG_DATA_DIRS") {
        for raw in datas.split(':').filter(|s| !s.is_empty()) {
            push(PathBuf::from(raw).join("vulkan/icd.d"));
        }
    }
    for dir in ICD_DIRS {
        push(PathBuf::from(dir));
    }
    dirs
}

/// Fingerprints the effective Vulkan ICD manifests and driver shared libraries
/// in loader search order, including `VK_ADD_DRIVER_FILES` and loader filters.
pub(super) fn driver_fingerprint_with(
    override_env: Option<(&str, &str)>,
    add_drivers: Option<&str>,
    drivers_select: Option<&str>,
    drivers_disable: Option<&str>,
    icd_dirs: &[PathBuf],
    ld_library_path: Option<&str>,
) -> String {
    let mut items = Vec::new();
    if let Some(sel) = drivers_select {
        items.push(format!("env:VK_LOADER_DRIVERS_SELECT={sel}"));
    }
    if let Some(dis) = drivers_disable {
        items.push(format!("env:VK_LOADER_DRIVERS_DISABLE={dis}"));
    }
    if let Some((var, value)) = override_env {
        items.push(format!("env:{var}={value}"));
        fingerprint_icd_list(value, ld_library_path, &mut items);
    } else {
        if let Some(add) = add_drivers {
            items.push(format!("env:VK_ADD_DRIVER_FILES={add}"));
            fingerprint_icd_list(add, ld_library_path, &mut items);
        }
        for dir in icd_dirs {
            fingerprint_icd_dir(dir, ld_library_path, &mut items);
        }
    }
    items.join("|")
}

fn fingerprint_icd_list(value: &str, ld_library_path: Option<&str>, items: &mut Vec<String>) {
    for raw in value.split(':').filter(|s| !s.is_empty()) {
        let path = Path::new(raw);
        if path.is_dir() {
            fingerprint_icd_dir(path, ld_library_path, items);
        } else {
            fingerprint_icd_manifest(path, ld_library_path, items);
        }
    }
}

fn fingerprint_icd_dir(dir: &Path, ld_library_path: Option<&str>, items: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("json"))
        .collect();
    paths.sort();
    for path in paths {
        fingerprint_icd_manifest(&path, ld_library_path, items);
    }
}

fn fingerprint_icd_manifest(path: &Path, ld_library_path: Option<&str>, items: &mut Vec<String>) {
    items.push(file_identity(path));
    let Ok(text) = fs::read_to_string(path) else {
        return;
    };
    let Ok(val) = serde_json::from_str::<serde_json::Value>(&text) else {
        return;
    };
    let Some(lib) = val["ICD"]["library_path"].as_str() else {
        return;
    };
    let lib_path = PathBuf::from(lib);
    if lib_path.is_absolute() {
        items.push(file_identity(&lib_path));
    } else if lib.contains('/') {
        let resolved = path
            .parent()
            .map(|parent| parent.join(lib))
            .unwrap_or(lib_path);
        items.push(file_identity(&resolved));
    } else {
        let mut search: Vec<PathBuf> = Vec::new();
        if let Some(parent) = path.parent() {
            search.push(parent.to_path_buf());
        }
        if let Some(ld) = ld_library_path {
            search.extend(ld.split(':').filter(|s| !s.is_empty()).map(PathBuf::from));
        }
        for std_dir in [
            "/usr/lib",
            "/usr/lib64",
            "/usr/lib/x86_64-linux-gnu",
            "/usr/lib/aarch64-linux-gnu",
        ] {
            search.push(PathBuf::from(std_dir));
        }
        if let Some(resolved) = search.into_iter().map(|d| d.join(lib)).find(|p| p.exists()) {
            items.push(file_identity(&resolved));
        } else {
            items.push(format!("lib:{lib}"));
        }
    }
}
