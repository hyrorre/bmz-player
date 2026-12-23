use super::*;

#[test]
fn beatoraja_note_index_maps_4k_lanes_without_scratch() {
    assert_eq!(beatoraja_note_index(Lane::Key1, LayoutKeyMode::K4), 0);
    assert_eq!(beatoraja_note_index(Lane::Key2, LayoutKeyMode::K4), 1);
    assert_eq!(beatoraja_note_index(Lane::Key3, LayoutKeyMode::K4), 2);
    assert_eq!(beatoraja_note_index(Lane::Key4, LayoutKeyMode::K4), 3);
    assert_eq!(beatoraja_note_index(Lane::Scratch, LayoutKeyMode::K4), 3);
}

#[test]
fn beatoraja_note_index_maps_8k_lanes_without_scratch() {
    assert_eq!(beatoraja_note_index(Lane::Key1, LayoutKeyMode::K8), 0);
    assert_eq!(beatoraja_note_index(Lane::Key2, LayoutKeyMode::K8), 1);
    assert_eq!(beatoraja_note_index(Lane::Key3, LayoutKeyMode::K8), 2);
    assert_eq!(beatoraja_note_index(Lane::Key4, LayoutKeyMode::K8), 3);
    assert_eq!(beatoraja_note_index(Lane::Key5, LayoutKeyMode::K8), 4);
    assert_eq!(beatoraja_note_index(Lane::Key6, LayoutKeyMode::K8), 5);
    assert_eq!(beatoraja_note_index(Lane::Key7, LayoutKeyMode::K8), 6);
    assert_eq!(beatoraja_note_index(Lane::Key8, LayoutKeyMode::K8), 7);
    assert_eq!(beatoraja_note_index(Lane::Scratch, LayoutKeyMode::K8), 0);
}
