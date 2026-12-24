//! UI policy is separate from options negotiated with a running session.
use super::Agent;
#[derive(Clone, Copy)]
pub(crate) struct AgentCapabilities {
    pub temporary: bool,
    pub native_history: bool,
    pub permissions: bool,
    pub chat_only: bool,
    pub team: bool,
    pub model_probe: bool,
    pub stable_release: bool,
}
impl Agent {
    pub(crate) fn features(self) -> AgentCapabilities {
        let built_in = self != Self::Acp;
        AgentCapabilities {
            temporary: built_in,
            native_history: built_in && !self.native(),
            permissions: built_in,
            chat_only: matches!(self, Self::CodeWhale | Self::Jcode | Self::Pi),
            team: built_in,
            model_probe: built_in,
            stable_release: built_in,
        }
    }
}
#[test]
fn controls_cover_each_backend_without_guessing_custom_acp_support() {
    for a in Agent::ALL {
        let f = a.features();
        assert_eq!(f.temporary, a != Agent::Acp);
        assert_eq!(f.team, f.permissions);
        assert!(!f.chat_only || f.permissions);
        assert_eq!(f.native_history, !a.native() && a != Agent::Acp);
    }
}
