# Integration contract

> This document covers the classic interface (`--classic`). See the [desktop agent guide](../README.md) for whole-screen capture and API access.

Independent original Rust application, package okno-assistant, product «Окно».
No screenshots/audio leave the local machine; view is on explicit user gesture.
Only native, allowlisted benign editor targets and bundled fixture; no real browser automation,
no elevation, password fields, global screen recording, shell commands, chains or scripts.
No input dispatch until instance + bounds + current foreground match and human confirms.
If a GUI confirmation took focus, show explicit countdown for the user to focus target manually.
No automatic activation; if target cannot be verified or Wayland unavailable, disable actions.
Use deterministic native fixtures and test fakes for known action outcomes.

- types.rs: Target {id:u64,pid:u32,generation:u64,title:String,width:u32,height:u32}; Frame {width:u32,height:u32,rgba:Vec<u8>}; Action::{Click{x:u32,y:u32},TypeText(String)}.
- linux.rs / windows.rs: pub fn list_targets()->Result<Vec<Target>,String>; inspect(id:u64)->Result<Target,String>; capture(&Target)->Result<Frame,String>; execute(&Target,&Action)->Result<(),String>. Core validates authorization; backends independently deny unsupported/unsafe inputs.
- core.rs: agree interface quickly with root+UI. Needs explicit single-use propose/confirm/stop, reject changed target, expired, second confirm, invalid action, frame dimensions mismatch. For asynchronous workers UI owns epoch discard and never dispatches from callback.
- planner.rs: parse(text:&str,target:&Target,selected:Option<(u32,u32)>)->Result<Action,String>; local deterministic parser. voice.rs: listen(cancel:&AtomicBool)->Result<String,String> worker only; status()->Result<String,String>; opt-in, no network.
- ui.rs: pub fn launch()->Result<(),String>, owns native app. Root exposes crate::platform functions via per-OS reexports and supports a --demo flag; use ui::launch(demo:bool) instead, final signature. Coordinate with core.
- QA fixture must be standalone and whitelisted explicitly under process binary name okno-fixture; path ownership and securing local target matter. No user-private UI/screenshots for tests.
