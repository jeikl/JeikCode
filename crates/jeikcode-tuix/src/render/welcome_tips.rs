//! Fixed "getting started" recommendations for the welcome banner. The list
//! mirrors the WebUI onboarding shortcuts and uses the right-hand welcome
//! space as a second column when needed.

use crate::i18n::Msg;
use rand::Rng;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tip {
    pub cmd: &'static str,
    pub desc: Msg<'static>,
}

/// Curated seven-command + shortcut list shown on the welcome screen, in order.
pub const TIPS: &[Tip] = &[
    Tip {
        cmd: "/provider",
        desc: Msg::WelcomeTipProvider,
    },
    Tip {
        cmd: "/modelsadd",
        desc: Msg::WelcomeTipProvider,
    },
    Tip {
        cmd: "/tokens",
        desc: Msg::WelcomeTipTokens,
    },
    Tip {
        cmd: "/webui",
        desc: Msg::WelcomeTipWebui,
    },
    Tip {
        cmd: "/new",
        desc: Msg::WelcomeTipSession,
    },
    Tip {
        cmd: "/sessions",
        desc: Msg::WelcomeTipResume,
    },
    Tip {
        cmd: "/language",
        desc: Msg::WelcomeTipLanguage,
    },
    Tip {
        cmd: "Ctrl+T",
        desc: Msg::WelcomeTipCtrlT,
    },
    Tip {
        cmd: "PageUp/Down",
        desc: Msg::WelcomeTipPageKeys,
    },
    Tip {
        cmd: "Ctrl+PgUp/PgDn",
        desc: Msg::WelcomeTipTaskPageKeys,
    },
];

/// Fixed recommendation list — cached indices are kept for replay parity.
pub fn choose_pool_indices(_rng: &mut impl Rng) -> Vec<usize> {
    (0..TIPS.len()).collect()
}

/// Resolve cached indices back to the fixed curated list.
pub fn tips_from_indices(_indices: &[usize]) -> Vec<Tip> {
    TIPS.to_vec()
}

/// The fixed recommendation list.
pub fn choose_tips(rng: &mut impl Rng) -> Vec<Tip> {
    tips_from_indices(&choose_pool_indices(rng))
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};

    fn fixed(seed: u64) -> StdRng {
        StdRng::seed_from_u64(seed)
    }

    #[test]
    fn returns_the_curated_tips_in_order() {
        let cmds: Vec<&str> = choose_tips(&mut fixed(1)).iter().map(|t| t.cmd).collect();
        assert_eq!(
            cmds,
            vec![
                "/provider",
                "/modelsadd",
                "/tokens",
                "/webui",
                "/new",
                "/sessions",
                "/language",
                "Ctrl+T",
                "PageUp/Down",
                "Ctrl+PgUp/PgDn"
            ]
        );
    }

    #[test]
    fn deterministic_and_includes_provider() {
        let a: Vec<_> = choose_tips(&mut fixed(42)).iter().map(|t| t.cmd).collect();
        let b: Vec<_> = choose_tips(&mut fixed(42)).iter().map(|t| t.cmd).collect();
        assert_eq!(a, b);
        assert_eq!(a[0], "/provider");
    }
}
