# Bootstrap hack ledger

The single JSON block below is executable policy checked by
`scripts/arch-check.py`. `arch/layers.toml` declares the current milestone.
Expiry is inclusive: an entry expiring at or before the current milestone fails
policy checks.

```json
{
  "version": 1,
  "hacks": []
}
```

## Retired bootstrap ledger notes

- `BOOT-4K`, `BOOT-STATIC`, `BOOT-UNSAFE`, `BOOT-ABORT` and `X86-SMP-DEFERRED`
  were retired during early bring-up (see `adr/` for the corresponding
  architectural decision records).
- New trusted authority requires review and exact `unsafe_budget.toml` entries;
  ordinary native component crates must forbid unsafe code.
