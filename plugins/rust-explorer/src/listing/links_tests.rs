use super::*;
use std::collections::HashMap;

fn on(links: &[(&str, &str)], plain: &[&str]) -> impl Fn(&Path) -> Step {
    let links: HashMap<String, String> = links.iter().map(|(a, b)| (a.to_lowercase(), b.to_string())).collect();
    let plain: Vec<String> = plain.iter().map(|p| p.to_lowercase()).collect();
    move |p| {
        let p = p.to_string_lossy().to_lowercase();
        match links.get(&p) {
            Some(to) => Step::Link(to.into()),
            None if plain.contains(&p) => Step::Plain,
            None => Step::Unknown,
        }
    }
}

fn go(dir: &str, name: &str, links: &[(&str, &str)], plain: &[&str]) -> Option<String> {
    let local = |root: &Path| !root.to_string_lossy().eq_ignore_ascii_case(r"Z:\");
    settle(Path::new(dir), &name.into(), local, on(links, plain)).map(|p| p.to_string_lossy().into_owned())
}

#[test]
fn a_link_is_followed_on_this_computers_drives() {
    let plain = [r"C:\data", r"C:\data\real.txt", r"D:\x", r"D:\x\f"];
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", r"C:\data\real.txt")], &plain).as_deref(), Some(r"C:\data\real.txt"));
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", r"\\?\D:\x\f")], &plain).as_deref(), Some(r"D:\x\f"));
    // next to the link, up from it, and from the root of its drive
    assert_eq!(go(r"C:\data", "l", &[(r"C:\data\l", "real.txt")], &plain).as_deref(), Some(r"C:\data\real.txt"));
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", r"..\data\.\real.txt")], &plain).as_deref(), Some(r"C:\data\real.txt"));
    assert_eq!(go(r"C:\a\b", "l", &[(r"C:\a\b\l", r"\data\real.txt")], &plain).as_deref(), Some(r"C:\data\real.txt"));
    // one link after another
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", "m"), (r"C:\a\m", r"C:\data\real.txt")], &plain).as_deref(), Some(r"C:\data\real.txt"));
}

#[test]
fn no_step_of_the_way_may_leave_this_computer() {
    let plain = [r"C:\data", r"C:\data\real.txt"];
    for to in [r"\\server\share\f", r"\\?\UNC\server\share\f", r"UNC\server\share\f", r"\\?\Volume{1}\f", r"\\?\GLOBALROOT\Device\Mup\server\f", r"\\.\pipe\x", r"Z:\f", "C:real.txt"] {
        assert_eq!(go(r"C:\data", "l", &[(r"C:\data\l", to)], &plain), None, "{to}");
    }
    // the second link of a chain, and a folder on the way that is itself a link
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", "m"), (r"C:\a\m", r"\\server\share\f")], &plain), None);
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", r"C:\data\sub\f"), (r"C:\data\sub", r"\\server\share")], &plain), None);
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", r"C:\data\sub\f"), (r"C:\data\sub", r"Z:\")], &plain), None);
    // a folder on a server or a mapped drive is not asked at all; nor is a target that is not there
    assert_eq!(go(r"\\server\share", "l", &[], &[]), None);
    assert_eq!(go(r"Z:\a", "l", &[(r"Z:\a\l", r"Z:\a\f")], &[r"Z:\a\f"]), None);
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", r"C:\gone")], &plain), None);
    // links that lead to each other end, and so does a way up past the root
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", "m"), (r"C:\a\m", "l")], &plain), None);
    assert_eq!(go(r"C:\a", "l", &[(r"C:\a\l", r"..\..\..\x")], &plain), None);
}
