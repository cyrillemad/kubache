//! Kubache's optional login query. The running binaries supply their own build IDs.
//! This checks compatibility only. Access control still belongs to the gate.
use sunrise_protocol::packets::login;

const CHANNEL: &str = "kubache:build";
const TRANSACTION: i32 = 1;

/// Set by the release build for both client and dedicated server.
pub fn id() -> Option<&'static str> {
    option_env!("KUBACHE_BUILD_ID").filter(|s| !s.is_empty())
}

/// Never send the expected value to be echoed back.
pub(super) fn query() -> login::Clientbound {
    login::Clientbound::CustomQuery(login::CustomQuery {
        transaction: TRANSACTION,
        channel: CHANNEL.into(),
        data: Vec::new(),
    })
}

/// Keep vanilla's negative answer for unknown requests and unversioned clients.
pub fn answer(q: login::CustomQuery, build: Option<&str>) -> login::Serverbound {
    let payload = build
        .filter(|s| !s.is_empty() && q.channel == CHANNEL && q.data.is_empty())
        .map(|s| s.as_bytes().to_vec());
    login::Serverbound::CustomQueryAnswer(login::CustomQueryAnswer {
        transaction: q.transaction,
        payload,
    })
}

pub(super) fn matches(packet: &login::Serverbound, required: &str) -> bool {
    matches!(packet, login::Serverbound::CustomQueryAnswer(a)
        if a.transaction == TRANSACTION && a.payload.as_deref() == Some(required.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unrelated_queries_keep_their_negative_answer() {
        for (channel, data) in [("other:build", vec![]), (CHANNEL, vec![1])] {
            let q = login::CustomQuery {
                transaction: 97,
                channel: channel.into(),
                data,
            };
            let login::Serverbound::CustomQueryAnswer(a) = answer(q, Some("alpha-14")) else {
                panic!("expected query answer")
            };
            assert_eq!(a.transaction, 97);
            assert!(a.payload.is_none());
        }
    }
}
