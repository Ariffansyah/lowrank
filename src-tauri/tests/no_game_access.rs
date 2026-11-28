//! LowRank stays passive: Valve's GSI, public web APIs and OS screen capture only.
//! This fails if the code or the dependency tree picks up anything that reads or writes another
//! process, injects into it, or synthesizes input, which is what VAC detects.

use std::path::Path;

const FORBIDDEN_CALLS: &[&str] = &[
    "ReadProcessMemory",
    "WriteProcessMemory",
    "OpenProcess",
    "VirtualAllocEx",
    "CreateRemoteThread",
    "SetWindowsHookEx",
    "SendInput",
    "keybd_event",
    "mouse_event",
    "process_vm_readv",
    "process_vm_writev",
    "ptrace",
    "LD_PRELOAD",
    "xdotool",
    "ydotool",
];

const FORBIDDEN_CRATES: &[&str] = &[
    "enigo", "rdev", "inputbot", "uinput", "evdev", "process-memory", "read-process-memory", "memflow",
    "dll-syringe", "detour", "retour", "minhook",
];

fn scan(dir: &Path, hits: &mut Vec<String>) {
    for entry in std::fs::read_dir(dir).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() {
            scan(&path, hits);
        } else if let Ok(text) = std::fs::read_to_string(&path) {
            hits.extend(FORBIDDEN_CALLS.iter().filter(|f| text.contains(**f)).map(|f| format!("{}: {f}", path.display())));
        }
    }
}

#[test]
fn source_never_touches_the_game_process() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut hits = vec![];
    scan(&root.join("src"), &mut hits);
    scan(&root.join("../src"), &mut hits);
    assert!(hits.is_empty(), "{hits:#?}");
}

#[test]
fn no_input_or_memory_crates() {
    let lock = std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.lock")).unwrap();
    let found: Vec<&&str> = FORBIDDEN_CRATES.iter().filter(|c| lock.contains(&format!("name = \"{c}\"\n"))).collect();
    assert!(found.is_empty(), "{found:?}");
}
