// Stands in for `cloudflare:workers`, which only the Workers runtime has.

export class DurableObject {
  constructor(
    readonly ctx: unknown,
    readonly env: unknown,
  ) {}
}
