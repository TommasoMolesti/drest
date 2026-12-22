//! How errors read, for the people who see them in the client and traces.

use drest_core::Error;

#[test]
fn not_leader_names_the_leader_when_known() {
    assert_eq!(
        Error::NotLeader { leader: Some(3) }.to_string(),
        "not the leader; the leader is node 3"
    );
    assert_eq!(
        Error::NotLeader { leader: None }.to_string(),
        "not the leader; no leader known"
    );
}

#[test]
fn membership_errors_say_whether_to_try_again() {
    assert_eq!(
        Error::Busy.to_string(),
        "the leader cannot change the members yet; try again"
    );
    assert_eq!(
        Error::ChangeRefused.to_string(),
        "this change of members is not allowed"
    );
}

#[test]
fn roles_have_the_names_traces_use() {
    use drest_core::Role;
    assert_eq!(Role::Follower.name(), "follower");
    assert_eq!(Role::Candidate.name(), "candidate");
    assert_eq!(Role::Leader.name(), "leader");
}
