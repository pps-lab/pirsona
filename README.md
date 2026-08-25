# Pirsona: Privacy-Preserving User Presence Verification for the Web

On a computer which already has Rust, Noir, and npm installed, to run all benchmarks and generate the figures seen in the paper, run:

```bash
cargo bench --package zk-passkeys --bench full_protocol
cargo bench --package zk-passkeys --bench database
(cd benchmarks; npm ci)
python3 ./scripts/full_protocol_to_latex.py
```

Note that this should take ~8 hours, and will require a machine with 512 GB of RAM. The python script will automatically handle running the ZK benchmarks and computing the network costs for the protocol.
To run partial benchmarks on a smaller machine, one should edit the database sizes at the top of ``full_protocol.rs`` and ``database.rs`` in the benches folder.

If Nargo isn't installed, the last line can be replaced with 
```bash
python3 ./scripts/full_protocol_to_latex.py --precompiled-zk
```

## Running on AWS cluster:

Connecting:
```bash
ssh -i "Boyan Pirsona Testing.pem" ec2-user@ec2-18-223-32-90.us-east-2.compute.amazonaws.com
```


```bash
sudo yum install git -y
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh
sudo yum install npm
sudo yum install gcc
curl -L https://raw.githubusercontent.com/noir-lang/noirup/main/install | bash
source ~/.bashrc
noirup -v 1.0.0-beta.5
source ~/.bashrc

git clone https://github.com/pps-lab/zk-passkeys
cd zk-passkeys/
git checkout zk_proof
(cd benchmarks; npm ci)

date
cargo bench --package zk-passkeys --bench full_protocol
date
cargo bench --package zk-passkeys --bench database
date
python3 ./scripts/full_protocol_to_latex.py
sed -i \
    's/let (msg_block) = build_msg_block/let msg_block = build_msg_block/' \
    /home/ec2-user/nargo/github.com/noir-lang/sha256/v0.3.0/src/sha256/tests.nr
date
python3 ./scripts/full_protocol_to_latex.py
```

Copying results. From my local terminal in Downloads folder:
```sh
MACHINE=ec2-user@ec2-18-223-32-90.us-east-2.compute.amazonaws.com
FOLDER=c8i-96x
mkdir ./$FOLDER
scp -r -i "Boyan Pirsona Testing.pem" $MACHINE:~/zk-passkeys/target/criterion ./$FOLDER/criterion
scp -r -i "Boyan Pirsona Testing.pem" $MACHINE:~/zk-passkeys/scripts ./$FOLDER/scripts
```



## Future Optimizations:

- Stop re-initializing memory to 0 in make_db_with_hashes, and make it so comparing databases only compares the hashes that have actually been set
- Instead of hashes, store raw public keys in Merkle leaves. Update ZK circuit to have one fewer hash.

## High-level description

For now just ask me (Boyan), or see [intro presentation](https://docs.google.com/presentation/d/18ryxeKsO_EQYx3ZTe3tkHtVp1FkdR9TCyd3kmgLw_QQ/edit)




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