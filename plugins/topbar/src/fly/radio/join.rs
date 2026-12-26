//! topbar flyouts: joining a Wi-Fi network that has no saved profile yet (a password, or none for an open one).

use super::*;
use super::wlan::ssid_bytes;

fn esc(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// The security a Wi-Fi profile can be made for from just a password, as the XML authentication name. None for
/// enterprise networks (WPA/WPA2/WPA3-Enterprise, the 192-bit one included) and anything unknown: those need a
/// username, a certificate or a server check that only Windows' own Wi-Fi settings ask for (#1339).
pub(super) fn join_auth(auth: i32) -> Option<&'static str> {
    match auth {
        1 => Some("open"),
        4 => Some("WPAPSK"),
        7 => Some("WPA2PSK"),
        9 => Some("WPA3SAE"),
        _ => None,
    }
}

/// Saves a profile for a new network on the adapter `g` and connects. shortcut: only open and WPA/WPA2/WPA3 personal (password) networks; enterprise ones go to Windows settings.
pub(in crate::fly) unsafe fn wifi_join(n: &Net, pass: &str, g: &windows_sys::core::GUID) {
    let Some(auth) = join_auth(n.auth) else { return }; // enterprise: only Windows' own settings can join it
    let key = if auth == "open" { String::new() } else { pass.into() };
    let sec = if auth == "open" {
        "<authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption>".to_string()
    } else {
        format!("<authEncryption><authentication>{auth}</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption><sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>", esc(&key))
    };
    let name = esc(&n.ssid);
    // the profile name is our label; the SSID itself must stay the exact bytes, so a non-UTF-8 one goes as hex
    let ssid_xml = if std::str::from_utf8(&n.raw).is_ok() { format!("<name>{name}</name>") } else { format!("<hex>{}</hex>", ssid_hex(&n.raw)) };
    // Never over a profile that is saved already: a network that only carries the name of a saved one (an open one
    // with the home network's name) would replace that profile and its key, and the clean-up below would delete it.
    // A taken name gets a number, as Windows does it; the profile made here is the only one deleted again.
    const ERROR_ALREADY_EXISTS: u32 = 183;
    let mut made = None;
    for profile in profile_names(&n.ssid) {
        let xml = format!("<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\"><name>{}</name><SSIDConfig><SSID>{ssid_xml}</SSID></SSIDConfig><connectionType>ESS</connectionType><connectionMode>auto</connectionMode><MSM><security>{sec}</security></MSM></WLANProfile>", esc(&profile));
        let x = wide(&xml);
        let mut reason = 0u32;
        match with_iface(g, |h, g| WlanSetProfile(h, g, 0, x.as_ptr(), null(), 0, null_mut(), &mut reason)) {
            Some(0) => { made = Some(profile); break; }
            Some(ERROR_ALREADY_EXISTS) => continue,
            _ => break,
        }
    }
    if let Some(profile) = made {
        wifi_connect(&profile, g);
        start_connecting(&n.ssid, g);
        drop_if_never_connects(profile, n.ssid.clone(), *g);
    } else {
        NOTE.set(t!("Не удалось сохранить сеть (неверный формат пароля?)", "Could not save the network (wrong password format?)", ja: "ネットワークを保存できませんでした (パスワードの形式が違いませんか?)", pt: "Não foi possível salvar a rede (formato de senha errado?)", zh: "无法保存网络（密码格式有误？）", es: "No se pudo guardar la red (¿formato de contraseña incorrecto?)", de: "Das Netzwerk konnte nicht gespeichert werden (falsches Kennwortformat?)", fr: "Impossible d’enregistrer le réseau (format de mot de passe incorrect ?)", tr: "Ağ kaydedilemedi (parola biçimi yanlış olabilir mi?)", tw: "無法儲存網路（密碼格式錯誤？）", uk: "Не вдалося зберегти мережу (неправильний формат пароля?)").into());
    }
}

/// The names tried for a new profile of the network `ssid`: its own, then "`ssid` 2" to "`ssid` 9".
pub(super) fn profile_names(ssid: &str) -> impl Iterator<Item = String> + '_ {
    (1..=9).map(move |n| if n == 1 { ssid.to_string() } else { format!("{ssid} {n}") })
}

/// A new profile that has not connected within 25 s (a wrong password, mostly) is deleted: Windows would keep it and
/// the row would never ask for the password again. On its own thread: the flyout may be closed by then.
/// Connected through another profile of the same network (a second try with the right password) does not count:
/// this one is still the wrong one and goes.
fn drop_if_never_connects(profile: String, ssid: String, g: windows_sys::core::GUID) {
    crate::shared::spawn(move || unsafe {
        for _ in 0..25 {
            thread::sleep(std::time::Duration::from_secs(1));
            if connected_to(&g, &ssid) {
                // only when Windows names another profile outright: one it does not name is taken for ours and kept
                if connected_profile(&g).is_none_or(|p| p.is_empty() || p.to_lowercase() == profile.to_lowercase()) {
                    return;
                }
                break;
            }
        }
        let w = wide(&profile); // the one made here, never another profile of that network
        with_iface(&g, |h, g| WlanDeleteProfile(h, g, w.as_ptr(), null()));
    });
}

/// The name of the profile the adapter is connected through, None while it is not fully connected.
unsafe fn connected_profile(g: &windows_sys::core::GUID) -> Option<String> {
    with_iface(g, |h, g| {
        let (mut size, mut data) = (0u32, null_mut());
        if WlanQueryInterface(h, g, wlan_intf_opcode_current_connection, null(), &mut size, &mut data, null_mut()) != 0 {
            return None;
        }
        let at = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
        let name = at.strProfileName;
        let len = name.iter().position(|&c| c == 0).unwrap_or(name.len());
        let found = (at.isState == wlan_interface_state_connected).then(|| String::from_utf16_lossy(&name[..len]));
        WlanFreeMemory(data as *const _);
        found
    })
    .flatten()
}

/// Fully connected to `ssid`: still authenticating does not count, a wrong password gets that far.
unsafe fn connected_to(g: &windows_sys::core::GUID, ssid: &str) -> bool {
    with_iface(g, |h, g| {
        let (mut size, mut data) = (0u32, null_mut());
        if WlanQueryInterface(h, g, wlan_intf_opcode_current_connection, null(), &mut size, &mut data, null_mut()) != 0 {
            return false;
        }
        let at = &*(data as *const WLAN_CONNECTION_ATTRIBUTES);
        let a = &at.wlanAssociationAttributes;
        let ok = at.isState == wlan_interface_state_connected && ssid_label(ssid_bytes(&a.dot11Ssid)) == ssid;
        WlanFreeMemory(data as *const _);
        ok
    })
    .unwrap_or(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_profile_takes_a_free_name_instead_of_a_saved_ones() {
        let names: Vec<String> = profile_names("Home").collect();
        assert_eq!(names.len(), 9);
        assert_eq!(&names[..3], ["Home", "Home 2", "Home 3"]);
    }
}
