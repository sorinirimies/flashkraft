#![no_main]
use flashkraft_core::{MultiState, MultiUpdate};
use flashkraft_gui::privileged_helper::parse_args;
use libfuzzer_sys::fuzz_target;

// The GUI reads the privileged helper's stdout line by line, and the helper
// reads its command line: both are input from another process. Whatever
// arrives must parse or be skipped, and applying it to the UI state must
// never panic or leave a fraction outside 0..=1.
fuzz_target!(|data: &[u8]| {
    let text = String::from_utf8_lossy(data);
    let mut state = MultiState::new(&["a".to_string(), "b".to_string()]);
    for line in text.lines() {
        if let Ok(update) = serde_json::from_str::<MultiUpdate>(line) {
            // What we read is what we would write.
            let json = serde_json::to_string(&update).expect("updates serialise");
            let again: MultiUpdate = serde_json::from_str(&json).expect("and parse again");
            // NaN never equals itself; compare through the wire form.
            assert_eq!(json, serde_json::to_string(&again).expect("serialise"));
            state.apply(&update);
            let overall = state.overall();
            assert!(overall.is_nan() || (0.0..=1.0).contains(&overall));
        }
    }
    let args: Vec<String> = text.split_ascii_whitespace().map(str::to_string).collect();
    if let Some(Ok(request)) = parse_args(&args) {
        assert!(!request.devices.is_empty());
    }
});
