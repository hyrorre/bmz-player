CREATE TABLE `deleted_score_tombstones` (
	`player_id` text NOT NULL,
	`idempotency_key` text NOT NULL,
	`deleted_at` integer DEFAULT (unixepoch('subsec') * 1000) NOT NULL,
	PRIMARY KEY(`player_id`, `idempotency_key`),
	FOREIGN KEY (`player_id`) REFERENCES `profiles`(`id`) ON UPDATE no action ON DELETE cascade
);
--> statement-breakpoint
CREATE TRIGGER `reject_deleted_score_resubmission`
BEFORE INSERT ON `scores`
WHEN NEW.`idempotency_key` != ''
  AND EXISTS (
    SELECT 1 FROM `deleted_score_tombstones`
    WHERE `player_id` = NEW.`player_id`
      AND `idempotency_key` = NEW.`idempotency_key`
  )
BEGIN
  SELECT RAISE(ABORT, 'SCORE_DELETED');
END;
