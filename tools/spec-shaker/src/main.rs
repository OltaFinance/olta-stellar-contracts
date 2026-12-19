//! `spec-shaker <file.wasm>...`: rewrites each wasm in place, with its `contractspecv0` section shaken.
//!
//! Why: soroban-sdk 29 refuses to build a contract outside stellar-cli, because the contract spec
//! is only correct after this post-processing step (build.rs of soroban-sdk 29.0.1). This binary
//! lets the build run without stellar-cli. It performs the same operation with the SDK's own
//! code: `soroban_spec::shaking::find_all` reads the markers, and `filter` keeps the functions
//! plus only the marked types and events. The executable code of the contract is not touched.
use std::{collections::BTreeSet, env, fs, process};

use soroban_spec::{read, shaking};
use stellar_xdr::{Limits, ScSpecEntry, ScSpecTypeDef, ScSpecUdtUnionCaseV0, WriteXdr};

const SECTION: &str = "contractspecv0";

fn main() {
    let fichiers: Vec<String> = env::args().skip(1).collect();
    if fichiers.is_empty() {
        eprintln!("usage: spec-shaker <file.wasm>...");
        process::exit(2);
    }
    for f in fichiers {
        let wasm = fs::read(&f).unwrap_or_else(|e| erreur(&f, &format!("read: {e}")));
        let entrees =
            read::from_wasm(&wasm).unwrap_or_else(|e| erreur(&f, &format!("spec: {e:?}")));
        let marqueurs = shaking::find_all(&wasm);
        let gardees: Vec<_> = shaking::filter(entrees.clone(), &marqueurs).collect();
        let mut spec = Vec::new();
        for e in &gardees {
            spec.extend(
                e.to_xdr(Limits::none())
                    .unwrap_or_else(|x| erreur(&f, &format!("xdr: {x}"))),
            );
        }
        let nouveau = remplacer_section(&wasm, SECTION, &spec).unwrap_or_else(|m| erreur(&f, &m));
        // Check: the spec read back must be exactly the one written.
        let relue =
            read::from_wasm(&nouveau).unwrap_or_else(|e| erreur(&f, &format!("re-read: {e:?}")));
        if relue != gardees {
            erreur(&f, "the spec read back differs from the spec written");
        }
        verifier_references(&f, &gardees);
        fs::write(&f, &nouveau).unwrap_or_else(|e| erreur(&f, &format!("write: {e}")));
        println!(
            "{f}: kept {} of {} spec entries, {} markers, {} -> {} bytes",
            gardees.len(),
            entrees.len(),
            marqueurs.len(),
            wasm.len(),
            nouveau.len()
        );
    }
}

/// Safety check: every named type (Udt) referenced by a kept function or type must itself be kept.
fn verifier_references(f: &str, gardees: &[ScSpecEntry]) {
    let mut definis = BTreeSet::new();
    for e in gardees {
        let nom = match e {
            ScSpecEntry::UdtStructV0(s) => s.name.to_utf8_string_lossy(),
            ScSpecEntry::UdtUnionV0(u) => u.name.to_utf8_string_lossy(),
            ScSpecEntry::UdtEnumV0(u) => u.name.to_utf8_string_lossy(),
            ScSpecEntry::UdtErrorEnumV0(u) => u.name.to_utf8_string_lossy(),
            _ => continue,
        };
        definis.insert(nom);
    }
    let mut cites = BTreeSet::new();
    for e in gardees {
        match e {
            ScSpecEntry::FunctionV0(fun) => {
                fun.inputs.iter().for_each(|i| citer(&i.type_, &mut cites));
                fun.outputs.iter().for_each(|t| citer(t, &mut cites));
            }
            ScSpecEntry::UdtStructV0(s) => {
                s.fields.iter().for_each(|c| citer(&c.type_, &mut cites))
            }
            ScSpecEntry::UdtUnionV0(u) => {
                for c in u.cases.iter() {
                    if let ScSpecUdtUnionCaseV0::TupleV0(t) = c {
                        t.type_.iter().for_each(|x| citer(x, &mut cites));
                    }
                }
            }
            ScSpecEntry::EventV0(ev) => ev.params.iter().for_each(|p| citer(&p.type_, &mut cites)),
            _ => {}
        }
    }
    let manquants: Vec<_> = cites.difference(&definis).collect();
    if !manquants.is_empty() {
        erreur(f, &format!("types referenced but removed: {manquants:?}"));
    }
    println!("{f}: kept types {definis:?}");
}

fn citer(t: &ScSpecTypeDef, cites: &mut BTreeSet<String>) {
    match t {
        ScSpecTypeDef::Udt(u) => {
            cites.insert(u.name.to_utf8_string_lossy());
        }
        ScSpecTypeDef::Option(o) => citer(&o.value_type, cites),
        ScSpecTypeDef::Result(r) => {
            citer(&r.ok_type, cites);
            citer(&r.error_type, cites);
        }
        ScSpecTypeDef::Vec(v) => citer(&v.element_type, cites),
        ScSpecTypeDef::Map(m) => {
            citer(&m.key_type, cites);
            citer(&m.value_type, cites);
        }
        ScSpecTypeDef::Tuple(t) => t.value_types.iter().for_each(|x| citer(x, cites)),
        _ => {}
    }
}

fn erreur(f: &str, m: &str) -> ! {
    eprintln!("{f}: {m}");
    process::exit(1);
}

/// Replaces the content of the (unique) custom section `nom` (name) and keeps everything else byte for byte.
fn remplacer_section(wasm: &[u8], nom: &str, contenu: &[u8]) -> Result<Vec<u8>, String> {
    if wasm.len() < 8 || &wasm[0..4] != b"\0asm" {
        return Err("not a wasm module".into());
    }
    let mut sortie = wasm[0..8].to_vec();
    let mut i = 8;
    let mut trouvees = 0;
    while i < wasm.len() {
        let id = wasm[i];
        let (taille, n) = lire_leb(&wasm[i + 1..]).ok_or("unreadable section size")?;
        let debut = i + 1 + n;
        let fin = debut + taille as usize;
        if fin > wasm.len() {
            return Err("truncated section".into());
        }
        let charge = &wasm[debut..fin];
        let mut garder = true;
        if id == 0 {
            let (l, m) = lire_leb(charge).ok_or("unreadable section name")?;
            let nom_section = &charge[m..m + l as usize];
            if nom_section == nom.as_bytes() {
                trouvees += 1;
                let mut nouvelle = Vec::new();
                ecrire_leb(&mut nouvelle, nom.len() as u32);
                nouvelle.extend_from_slice(nom.as_bytes());
                nouvelle.extend_from_slice(contenu);
                sortie.push(0);
                ecrire_leb(&mut sortie, nouvelle.len() as u32);
                sortie.extend(nouvelle);
                garder = false;
            }
        }
        if garder {
            sortie.extend_from_slice(&wasm[i..fin]);
        }
        i = fin;
    }
    if trouvees != 1 {
        return Err(format!("found {trouvees} {nom} sections, expected one"));
    }
    Ok(sortie)
}

fn lire_leb(b: &[u8]) -> Option<(u32, usize)> {
    let mut r: u32 = 0;
    for (k, octet) in b.iter().enumerate().take(5) {
        r |= ((octet & 0x7f) as u32) << (7 * k);
        if octet & 0x80 == 0 {
            return Some((r, k + 1));
        }
    }
    None
}

fn ecrire_leb(v: &mut Vec<u8>, mut x: u32) {
    loop {
        let mut octet = (x & 0x7f) as u8;
        x >>= 7;
        if x != 0 {
            octet |= 0x80;
        }
        v.push(octet);
        if x == 0 {
            break;
        }
    }
}
