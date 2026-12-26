// Sizes, rates and times of the relay.

// Shared with the Rust types (crates/bmz-arena-proto/tests/fixtures/relay/constants.json).
export const PROTOCOL = 2
export const PLAY_RESUME_MS = 15_000
export const MAX_PEER_PLAY_START_BYTES = 900_000

/** How long the seat of a dropped connection is kept. */
export const HOLD_MS = 30_000
/** How long a new connection may take to send `join` or `resume`. */
export const JOIN_WAIT_MS = 10_000
/** How long a new room waits for its host. */
export const EMPTY_ROOM_MS = 60_000
/** A seat's connection that sent nothing for this long is taken as dropped. */
export const IDLE_MS = 8_000
/** How often the idle check runs while there is a connection. */
export const SWEEP_MS = 5_000
/** How long the reason of a closed room is kept for `resume`. */
export const CLOSED_KEEP_MS = 5 * 60_000

export const MAX_FRAME_BYTES = 1_048_576
export const MESSAGES_PER_SEC = 120
export const MESSAGES_BURST = 240
export const BYTES_PER_SEC = 512 * 1024
export const BYTES_BURST = 2 * 1024 * 1024
/** Connections that have not entered yet, on top of the seats. A further one closes the oldest. */
export const MAX_PENDING = 4

export const MIN_CAPACITY = 2
export const MAX_CAPACITY = 8
export const NAME_MAX_CHARS = 32
/** A longer `name` in a `join` breaks the protocol. */
export const MAX_JOIN_NAME_CHARS = 4096
/** Deepest nesting of a `body`, counting the body itself. */
export const MAX_BODY_DEPTH = 100

export const ROOM_ID_LENGTH = 8
/** Letters and digits without the ones that are easy to confuse (0, O, 1, I, L). */
export const ROOM_ID_ALPHABET = '23456789ABCDEFGHJKMNPQRSTUVWXYZ'

export const CLOSE_NORMAL = 1000
export const CLOSE_NO_JOIN = 4000
export const CLOSE_REPLACED = 4001
export const CLOSE_VIOLATION = 4002
export const CLOSE_OVER_LIMIT = 4008
export const CLOSE_IDLE = 4009
