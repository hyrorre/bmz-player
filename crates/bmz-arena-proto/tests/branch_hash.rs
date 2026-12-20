//! The hash of the branches a chart took.

use bmz_arena_proto::branch_hash;

#[test]
fn empty_value_is_the_hash_of_sixteen_zero_bytes() {
    assert_eq!(
        branch_hash(&[], &[]),
        "374708fff7719dd5979ec875d56cd2286f6d3cf7ec317a3b25632aab28ec37bb"
    );
}

#[test]
fn order_changes_the_value() {
    assert_ne!(branch_hash(&[1, 2], &[]), branch_hash(&[2, 1], &[]));
    assert_ne!(branch_hash(&[], &[1, 2]), branch_hash(&[], &[2, 1]));
}

#[test]
fn moving_the_boundary_between_the_lists_changes_the_value() {
    // The same numbers, split differently, must not collide.
    assert_ne!(branch_hash(&[1, 2], &[3]), branch_hash(&[1], &[2, 3]));
    assert_ne!(branch_hash(&[0], &[]), branch_hash(&[], &[0]));
}

#[test]
fn value_is_lowercase_hex_of_64_digits() {
    let hash = branch_hash(&[-1, 7], &[u64::MAX]);
    assert_eq!(hash.len(), 64);
    assert!(hash.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')));
}
