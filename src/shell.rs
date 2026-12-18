const ZSH: &str = include_str!("../shell/ctrlrsearch.zsh");

/// Which keys `init` binds.
#[derive(Clone, Copy)]
pub struct Bindings {
    pub ctrl_r: bool,
    pub up: bool,
}

/// The zsh integration: hooks that record every command, and the widgets
/// behind Ctrl-R and arrow-up.
pub fn zsh(bindings: Bindings) -> String {
    let mut script = String::from(ZSH);
    let mut bind = |keys: &[&str], widget: &str| {
        script.push('\n');
        for keymap in ["emacs", "viins", "vicmd"] {
            for key in keys {
                script.push_str(&format!("bindkey -M {keymap} '{key}' {widget}\n"));
            }
        }
    };
    if bindings.ctrl_r {
        bind(&["^R"], "ctrlrsearch-search");
    }
    if bindings.up {
        // What arrow-up sends, with and without application cursor keys.
        bind(&["^[[A", "^[OA"], "ctrlrsearch-up");
    }
    script
}
