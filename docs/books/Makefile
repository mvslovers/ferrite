# Builds Ferrite's manuals.  Needs typst 0.15.1 and the bookmaster submodule
# (git submodule update --init docs/books/bookmaster).

TYPST ?= typst
BM    := bookmaster
# The PDF carries the edition: ml12-0001-0.pdf is the Draft of ML12-0001.
BOOKS := ml12-0001-0.pdf

.PHONY: all clean

all: $(BOOKS)

ml12-0001-%.pdf: ml12-0001.typ $(wildcard *.typ) $(wildcard guide/*.typ) $(wildcard ex/*/*) $(BM)/bookmaster.typ
	$(TYPST) compile --root . --font-path $(BM)/fonts --ignore-system-fonts $< $@

clean:
	rm -f *.pdf
