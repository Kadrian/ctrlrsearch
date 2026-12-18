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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn binds_only_the_keys_asked_for() {
        let binds = |ctrl_r, up| {
            let script = zsh(Bindings { ctrl_r, up });
            (
                script.contains("bindkey -M emacs '^R' ctrlrsearch-search"),
                script.contains("bindkey -M viins '^[OA' ctrlrsearch-up"),
            )
        };
        assert_eq!(binds(true, true), (true, true));
        assert_eq!(binds(true, false), (true, false));
        assert_eq!(binds(false, true), (false, true));
        // The widgets and the hooks are there either way.
        let bare = zsh(Bindings {
            ctrl_r: false,
            up: false,
        });
        assert!(!bare.contains("bindkey"));
        assert!(bare.contains("zle -N ctrlrsearch-up"));
        assert!(bare.contains("add-zsh-hook preexec"));
    }
}
