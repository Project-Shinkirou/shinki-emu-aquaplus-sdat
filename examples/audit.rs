use shinki_emu_aquaplus_sdat::{white_album::Scripts, Instruction, Pack, Token};
use std::{env, fs, io};

fn main() -> io::Result<()> {
    let data = fs::read(env::args_os().nth(1).expect("expected Script.sdat path"))?;
    let scripts = Scripts::open(&data)?;
    let mut counts = [0usize; 256];
    let mut files = 0;
    for entry in Pack::parse(&data)?.entries() {
        let (name, mut bytes) = entry?;
        let Some(path) = name.strip_suffix(b".bin") else {
            continue;
        };
        assert_eq!(scripts.lookup(path), Some(bytes));
        files += 1;
        while !bytes.is_empty() {
            let op = match Instruction::read(&mut bytes)?.command {
                Token::Integer(_) => 0,
                Token::Text { kind, .. } => kind,
                Token::Symbol(id) => id,
            };
            counts[op as usize] += 1;
        }
    }
    println!(
        "scripts={files} records={} tags={} flags_bytes={}",
        counts.iter().sum::<usize>(),
        counts.iter().filter(|&&n| n != 0).count(),
        scripts.flags.len()
    );
    Ok(())
}
