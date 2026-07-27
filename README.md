# Prover-of-Personhood

## TODOs:

Optimizations
- Parallelize
 - Response processing in client.rs
 - update_ancestor_hashes in server.rs
 - Stop re-initializing memory to 0 in make_db_with_hashes, and make it so comparing databases only compares the hashes that have actually been set

## High-level description

For now just ask me (Boyan), or see [intro presentation](https://docs.google.com/presentation/d/18ryxeKsO_EQYx3ZTe3tkHtVp1FkdR9TCyd3kmgLw_QQ/edit)




## Notes

- I use ```usize``` for indexing so if the database ever has more than 2^32 elements on a 32-bit architecture this code won't work.

<!-- ## TODOs

Write more documentation about what's going on here, as it's finished.

### ZK
- Write some Noir code just to see how it works?
- Figure out how to write an ECDSA signature checker
 - Find an ECDSA library
 - Make a test suite
 - Test some Noir code
 - Find something more optimized than Noir?
- Same as above for SHA256


### Passkeys / Browser Things

- Examine how calling passkeys API works.
- Check if there are other possibilities for accessing the hardware enclave

### Protocol

- Finish intro slides
- Specify all key protocol functions/handoffs in Rust -->


### Resources
(for Boyan so he doesn't forget)

- [Rust Benchmarking](https://www.compilenrun.com/docs/language/rust/rust-testing/rust-benchmark-tests/)
- [Comparison of PIR Schemes](https://github.com/0xalizk/PIR-Eng-Notes/blob/main/research/Group.1a.Stateless.Client.Stateful.Server/whispir_2024/WhisPIR_2024_notes.md#toc)