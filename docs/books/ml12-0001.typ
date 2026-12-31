#import "bookmaster/bookmaster.typ": *

#show: book.with(
  title: "Ferrite, a System/370 Emulator",
  subtitle: "User's Guide",
  short-title: "Ferrite User's Guide",
  product: "Ferrite",
  number: "ML12-0001-0",
  date: "January 2027",
  authors: ("Mike Großmann",),
  edition: [
    #text(font: head-font, weight: "bold", size: 11pt)[Draft (January 2027)]

    This edition applies to Version 1 Release 2 Modification 2 of Ferrite (ferrite 1.2.2),
    and to all subsequent releases and modifications until otherwise
    indicated in new editions.

    Comments on this book may be addressed to the issue tracker of the
    Ferrite repository on GitHub.

    © Copyright Mike Großmann 2026. This book is part of Ferrite and is
    distributed under the MIT License.
  ],
)

// Page breaks.  A table of up to a third of a page stays whole, a longer one
// repeats its heading.  A screen stays whole.  A paragraph that ends with a
// colon stays with what it introduces.
#show table: it => context if target() == "html" { it } else {
  layout(size => block(
    breakable: measure(it, width: size.width).height > 3in, it))
}
#show block.where(radius: 3pt): set block(breakable: false)
#let last-char(c) = if c.has("text") { c.text.last(default: "") } else if c.has("children") {
  let k = c.children.filter(x => x.func() != metadata and x != [ ])
  if k.len() > 0 { last-char(k.last()) } else { "" }
} else { "" }
#show par: it => context if target() == "html" or last-char(it.body) != ":" { it } else {
  block(sticky: true, it)
}

#part("index.html", title: [Ferrite User's Guide])[
#titlepage()
#contents()
#figures()

#heading(numbering: none)[About This Book] <about>

This book shows how to install Ferrite and how to run a System/370 on it:
how to make a CPC, load an operating system on it, operate it from a
terminal or through its Support Element, change its configuration, choose the
facilities of its CPU, bring a
system over from Hercules, look after its disks and tapes, connect it to
other systems, and find out what is wrong when it does not run. The complete
lists of commands, configuration keys, devices and messages are in the
references in Ferrite's repository.

The book describes Ferrite 1.2.2. Its screens were taken with versions from
1.0.0 on, and look a little different where a message has changed since. From
version 1.2.0 or later, or a build shortly before one of them, are those of Chapters 2 and 7,
the start of a system in Chapter 3, the debugging session in Chapter 4, and
some more in Chapters 4, 5, 6, 8, 9 and 12.

== Who Should Read This Book

You need no experience with an emulator. The book assumes that you can work
in a terminal of your host, and that you know the operating system you want
to run or have its books at hand: it shows how to load MVS or VM/370 and how
to shut it down, not how to use it. Chapter 3 is the exception. It takes you
through a first session with MVS, and gives every command that you need there.

== How This Book Is Organized

#deflist(width: 1.35in,
  [Chapter 1], [“Introducing Ferrite”.],
  [Chapter 2], [“Installing Ferrite”.],
  [Chapter 3], [“Your First System”.],
  [Chapter 4], [“Operating a CPC with ferrite run”.],
  [Chapter 5], [“The Support Element and ferritectl”.],
  [Chapter 6], [“Building Your Own CPC”.],
  [Chapter 7], [“The Facilities of the CPU”.],
  [Chapter 8], [“Moving Over from Hercules”.],
  [Chapter 9], [“Disks, Tapes and Other Media”.],
  [Chapter 10], [“Connections”.],
  [Chapter 11], [“VM and Its Guests”.],
  [Chapter 12], [“When Something Goes Wrong”.],
  [Appendix A], [“Ferrite on Windows”.],
  [Appendix B], [“Glossary”.],
)

== Conventions

#deflist(width: 1.35in,
  [#cmd("ferrite run")], [What you type as it stands, and the names of
    files, keys and messages.],
  [#var("directory")], [What you replace by a value of your own.],
  [#cmd("$")], [In a screen, the prompt of your host's shell. What follows it is
    the command; the lines without it are what the program wrote.],
  [#cmd("==>")], [In a screen, the command line of Ferrite's window.],
  [#cmd("…")], [In a screen, lines or the end of a line that the book leaves out.
    A line that is too long for the page goes on in the next one.],
)

== Related Publications

These are in Ferrite's repository, not in the archive with the programs:

#deflist(width: 2.35in,
  [#cmd("docs/first-cpc.md")], [_First Steps_: from nothing to a running
    MVS, on one page.],
  [#cmd("docs/reference/commands.md")], [Every command and option of
    #cmd("ferrite") and #cmd("ferritectl"), and the operator's commands.],
  [#cmd("docs/reference/configuration.md")], [Every file and key of a CPC
    directory.],
  [#cmd("docs/reference/devices.md")], [The devices that Ferrite models.],
  [#cmd("docs/reference/facilities.md")], [The facilities of the CPU, each with its
    instructions, limits and manual.],
  [#cmd("docs/messages.md")], [Every message, with what to do about it.],
  [#cmd("docs/se-api/openapi.yaml")], [The API of the Support Element.],
  [#cmd("docs/known-limits.md")], [What Ferrite does not do.],
  [#cmd("CHANGELOG.md")], [What is new in each version.],
)

#mainmatter()
]
#set page(numbering: "1")

#part("ug-intro.html", include "guide/ug-intro.typ")
#part("ug-install.html", include "guide/ug-install.typ")
#part("ug-first.html", include "guide/ug-first.typ")
#part("ug-run.html", include "guide/ug-run.typ")
#part("ug-se.html", include "guide/ug-se.typ")
#part("ug-own.html", include "guide/ug-own.typ")
#part("ug-facilities.html", include "guide/ug-facilities.typ")
#part("ug-hercules.html", include "guide/ug-hercules.typ")
#part("ug-media.html", include "guide/ug-media.typ")
#part("ug-connect.html", include "guide/ug-connect.typ")
#part("ug-vm.html", include "guide/ug-vm.typ")
#part("ug-trouble.html", include "guide/ug-trouble.typ")

#show: appendices
#part("ug-windows.html", include "guide/ug-windows.typ")
#part("ug-glossary.html", include "guide/ug-glossary.typ")

#part("index-terms.html", title: [Index])[
#heading(numbering: none)[Index]
#make-index()
]
