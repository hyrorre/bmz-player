CREATE TABLE `ir_client_version_policies` (
  `revision` integer PRIMARY KEY NOT NULL,
  `minimum_version` text,
  `updated_by` text NOT NULL,
  `updated_at` integer NOT NULL
);
