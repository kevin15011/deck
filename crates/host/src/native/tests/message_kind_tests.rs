use super::events::{codex_message_kind, promote_unphased_answer};
use deck2_shared::MessageKind::{Answer, Progress};
#[test]
fn phases_classify_lead_segments() {
    assert_eq!(codex_message_kind(None), Progress);
    assert_eq!(codex_message_kind(Some("commentary")), Progress);
    assert_eq!(codex_message_kind(Some("partial_answer")), Answer);
    assert_eq!(codex_message_kind(Some("final_answer")), Answer);
    let mut times = vec![deck2_shared::MessageTime { start: 0, at_ms: 1, kind: Some(Progress) }];
    promote_unphased_answer(&mut times);
    assert_eq!(times[0].kind, Some(Answer));
    times.push(deck2_shared::MessageTime { start: 5, at_ms: 2, kind: Some(Progress) });
    promote_unphased_answer(&mut times);
    assert_eq!(times[1].kind, Some(Progress));
}
