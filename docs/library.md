# The library

`CODER_LIBRARY` is a folder of `.tsv` files, each a help set as one text file.
He searches them for every step's ask (BM25) and the nearest pages go into
his prompt. They load in the background at start. The files are not in this
repo: help sets have owners.

See what an ask would be given:

```bash
comfy-coder library <folder> How do I declare a property?
```

## The format

UTF-8, tab-separated, a line break inside a field written `\n` and a backslash `\\`:

```
#title	DataFlex 2016 (18.2) help
#names	dataflex vdf
#weight	LanguageReference	1.5
LanguageReference	Property › Syntax	Property {type} {name} [{initial-value}]
```

`#title` is what he calls the set, `#names` the words that make an ask about
it, `#weight` how much a document counts. Every other line is a section: the
document, its label (`topic › section`) and its text.
