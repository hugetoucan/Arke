//! Read the Network virtual folder on a dedicated STA. Never open a share here.
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use windows::Win32::System::Com::{
    COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoInitializeEx, CoTaskMemFree, CoUninitialize,
};
use windows::Win32::UI::Shell::{
    BHID_EnumItems, FOLDERID_NetworkFolder, IEnumShellItems, IShellItem, KF_FLAG_DEFAULT,
    SHGetKnownFolderItem, SIGDN_DESKTOPABSOLUTEPARSING,
};

pub(crate) fn computers() -> windows::core::Result<Vec<PathBuf>> {
    // SAFETY: this worker owns the apartment and releases all interfaces before teardown.
    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }.ok()?;
    let result = enumerate();
    // SAFETY: balances the successful initialization above, including S_FALSE.
    unsafe { CoUninitialize() };
    result
}

fn enumerate() -> windows::core::Result<Vec<PathBuf>> {
    // SAFETY: valid known folder and default user on an initialized STA.
    let folder: IShellItem =
        unsafe { SHGetKnownFolderItem(&FOLDERID_NetworkFolder, KF_FLAG_DEFAULT, None) }?;
    // SAFETY: bind the live folder to its standard enumeration handler.
    let items: IEnumShellItems = unsafe { folder.BindToHandler(None, &BHID_EnumItems) }?;
    let mut hosts = BTreeMap::new();
    loop {
        let mut slot = [None];
        // SAFETY: Next may omit the fetched count for one element.
        unsafe { items.Next(&mut slot, None) }?;
        let [Some(item)] = slot else { break };
        // SAFETY: item is live and returns a task-allocated, terminated string.
        let Ok(name) = (unsafe { item.GetDisplayName(SIGDN_DESKTOPABSOLUTEPARSING) }) else {
            continue;
        };
        // SAFETY: copy the name before freeing it, including on invalid UTF-16.
        let path = unsafe { name.to_string() };
        // SAFETY: ownership of the allocation was transferred by GetDisplayName.
        unsafe { CoTaskMemFree(Some(name.0.cast())) };
        if let Ok(path) = path {
            add_host(&mut hosts, &path);
        }
    }
    Ok(hosts.into_values().collect())
}

fn add_host(hosts: &mut BTreeMap<String, PathBuf>, path: &str) {
    if let Some(host) = arke_core::net::share_server(Path::new(path))
        && host != ".."
        && !host.contains([':', '*', '?', '"', '<', '>', '|'])
    {
        hosts
            .entry(host.to_lowercase())
            .or_insert_with(|| PathBuf::from(format!(r"\\{host}")));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_unique_computer_roots_in_name_order() {
        let mut hosts = BTreeMap::new();
        for path in [
            r"\\NAS",
            r"\\nas\",
            r"\\desk",
            r"\\nas\docs",
            r"\\wsl$",
            r"\\host@SSL",
            r"\\?",
            r"\\..",
            r"::{printer}",
            "TV",
            "https://device",
        ] {
            add_host(&mut hosts, path);
        }
        assert_eq!(
            hosts.into_values().collect::<Vec<_>>(),
            [PathBuf::from(r"\\desk"), PathBuf::from(r"\\NAS")]
        );
    }
}
