#import "bookmaster/bookmaster.typ": *

// A captured screen, from ex/<name>.txt.  The files are the output as it
// was; what the book leaves out is left out here, and marked with "…".
//
//   #shot("ug-first/tree")                    all of it
//   #shot("ug-first/new", "$ ferrite", ("FE0827I", "FE0829I"))
//
// Each part is a line, by a text in it, or a pair: from the line with the
// one text through the line with the other, or through `end`, the last one.
// A search goes on where the last one ended.  A "…" on its own marks a cut
// at the beginning or the end.  `max` cuts long lines.
#let end = "\u{0}end"

#let shot-lines(name, parts, max) = {
  let all = read("ex/" + name + ".txt").split("\n")
  let blank(i) = all.at(i).trim() == ""
  let last = all.len() - 1
  while blank(last) { last -= 1 }
  let first = 0
  while blank(first) { first += 1 }
  let find(what, from) = {
    if what == end { return last }
    let i = from
    while i <= last and not all.at(i).contains(what) { i += 1 }
    assert(i <= last, message: name + ": no line with \"" + what + "\"")
    i
  }
  let out = ()
  let at = none // the line after the last one taken
  for p in if parts.len() == 0 { ((first, last),) } else { parts } {
    if p == "…" { out.push("…"); at = none; continue }
    let (a, b) = if type(p) == array and type(p.at(0)) == int { p } else {
      let (x, y) = if type(p) == array { p } else { (p, none) }
      let a = find(x, if at == none { 0 } else { at })
      (a, if y == none { a } else { find(y, a) })
    }
    if at != none and a > at { out.push("…") }
    for i in range(a, b + 1) { out.push(all.at(i)) }
    at = b + 1
  }
  out.map(l => {
    let c = l.clusters()
    if max != none and c.len() > max { c.slice(0, max).join() + " …" } else { l }
  })
}

// Up to 106 columns the text is made to fit; what is longer is folded.
#let shot(name, ..parts, max: none) = context {
  let lines = shot-lines(name, parts.pos(), max)
  let t = lines.join("\n")
  if target() == "html" { screen(t) } else {
    let cols = calc.max(..lines.map(l => l.clusters().len()))
    if cols > 106 { cols = 100 }
    layout(size => screen(text(
      size: calc.min(8pt, (size.width - 21pt) / (cols * 0.6)), hyphenate: false, t)))
  }
}
