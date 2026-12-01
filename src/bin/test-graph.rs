// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (c) 2006-2026 Jonas Fonseca <jonas.fonseca@gmail.com>

#[path = "../graph.rs"]
#[allow(dead_code)]
mod graph;

use graph::{Graph, Mode};
use std::io::{self, BufRead, BufWriter, IsTerminal, Write};

fn main() -> io::Result<()> {
    let input = io::stdin().lock();
    if input.is_terminal() {
        eprintln!(
            "tig: test-graph [--ascii]\n\nExample usage:\n\t# git log --pretty=raw --parents | ./test-graph\n\t# git log --pretty=raw --parents | ./test-graph --ascii"
        );
        std::process::exit(1);
    }
    let ascii = std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--ascii");
    let mut out = BufWriter::new(io::stdout().lock());
    let mut graph = Graph::new(Mode::V2);
    let mut pending = None;
    for line in input.split(b'\n') {
        let line = line?;
        if let Some(header) = line.strip_prefix(b"commit ") {
            let (names, title) = header
                .iter()
                .position(|&b| b == 0)
                .map_or((header, None), |offset| {
                    (&header[..offset], Some(&header[offset + 1..]))
                });
            let boundary = names.starts_with(b"-");
            let mut names = names
                .strip_prefix(b"-")
                .unwrap_or(names)
                .split(|&b| b == b' ');
            let id = names.next().unwrap();
            let parents: Vec<_> = names.filter(|parent| !parent.is_empty()).collect();
            pending = Some(graph.render(id, &parents, boundary, ascii));
            if let Some(title) = title {
                print(&mut out, pending.take().unwrap(), title)?;
            }
        } else if let Some(title) = line.strip_prefix(b"    ")
            && let Some(drawing) = pending.take()
        {
            print(&mut out, drawing, title)?;
        }
    }
    out.flush()
}

fn print(out: &mut impl Write, drawing: String, title: &[u8]) -> io::Result<()> {
    out.write_all(drawing.as_bytes())?;
    out.write_all(b" ")?;
    out.write_all(title)?;
    out.write_all(b"\n")
}
