# Translating EngineHook

The F10 menu in the game can be shown in other languages (the launcher's texts
follow). English is the language until the player chooses another in F10,
Overlay, "Menu language" (`interface_language` in `enginehook-settings.ini`); the
language of Windows is never looked at. You need no compiler and no programming
to translate: a text editor and the program are enough.

## The files

One file a language, in `crates/enginehook-text/lang/`:

| File | Language | State |
| --- | --- | --- |
| `en.ftl` | English | the source of every text |
| `it.ftl` `fr.ftl` `de.ftl` `es.ftl` `pt-br.ftl` | Italian, French, German, Spanish, Brazilian Portuguese | complete, not checked by a native speaker |
| `pl.ftl` `ru.ftl` `ja.ftl` `ko.ftl` `zh-cn.ftl` `zh-tw.ftl` | Polish, Russian, Japanese, Korean, Simplified and Traditional Chinese | the menu's own texts; the game's graphics settings still English; not checked by a native speaker |

When a native speaker has read a file through, the line "Not checked by a native
speaker yet" at its top and its row here are changed.

A file is plain text in UTF-8. Each text is one line, `name = text`:

```
f10-close = Chiudi
f10-now-is = Ora: { $value }
```

- The **name** stays as it is. It says where the text stands: `f10-...` is the
  menu opened with F10, `common-...` is used in several places.
- What stands in braces is a **value** the program puts in. Keep it exactly
  (`{ $value }`), anywhere in the sentence your language wants it.
- Lines that start with `#` in `en.ftl` are **notes for you**: what the text is
  for, and `# room: 14` when its place holds only about that many letters (a
  wide character of Chinese, Japanese or Korean counts as two).
- Translate from `en.ftl` only. A text your file does not have is shown in
  English, so a file may be unfinished.
- Leave as they are: names of techniques and products (FSR 4, V-sync, VRR, TAA,
  LOD, BVH, MSAA, HD, RT, GPU), key names where your keyboards print them in
  English, numbers and units.

### A count

Where a number changes the words, write one line for each form your language
has, and star the one for every other number:

```
launcher-files-found =
    { $count ->
        [one] { $count } file trovato
       *[other] { $count } file trovati
    }
```

The forms are `one` and `other` in English and German; `one`, `many`, `other`
in Italian, French, Spanish and Portuguese (`many` is for whole millions and
may be left out); `one`, `few`, `many`, `other` in Polish and Russian; only
`other` in Japanese, Korean and Chinese. An exact number can be an arm too:
`[0] no files`. Numbers themselves are written as your language writes them
(12,345 or 12.345 or 12 345; 7.5 or 7,5).

### Signs

A brace as a sign is written `{ "{" }`; a space at the very start or end of a
text `{ " " }`. Nothing else of the Fluent syntax is used: no terms (`-name`),
no attributes (`.title`), no functions.

## Trying your file without building

1. Make a folder `lang` beside `enginehook.exe` and put your file in it under
   its language's name, for example `lang/it.ftl`. It is laid over the built-in
   texts of that language: it may hold only the texts you changed.
2. Check it: `enginehook check-language lang/it.ftl`. Every fault is told with
   its line, and how many texts are still English.
3. Start the game, press F10, choose your language under Overlay. A text of
   your file with a fault is not used (the built-in one shows) and the log says
   which.

A language that is not in the list yet needs one line of code: ask for it, or
try your texts meanwhile under the name of a listed language you do not use.

## What is checked

When the program is built, and by `check-language`:

- a name that no English text has (renamed or removed: delete the line);
- a value that the English text does not have, or one of its values missing;
- a form of a count that your language never uses;
- a text longer than the room of its place;
- a space at an end where the English text has none.

A fault stops the build, so a wrong file never reaches a player. The tests add:
every English text is used by the code; every text of the menu fits its place
in every language at 1920 x 1080 and every character has a glyph
(`enginehook-adapter`, `every_text_fits_in_every_language`). A line a little
too long is drawn up to 18 % smaller before it is cut with "...".

## What is not translated

Log lines, the names of stops and refusals, the keys and values of the settings
files, the F9 performance figures, command-line help and developer texts stay
English, so that a report can be read by everyone who helps.

## Known limits

- Right-to-left languages (Arabic, Hebrew) are not supported: the menu lays its
  rows out left to right and draws one character after another.
- Characters outside Latin, Greek and Cyrillic come from fonts of Windows
  (Microsoft YaHei UI, Microsoft JhengHei UI, Yu Gothic UI, Malgun Gothic).
  Under Wine or Proton the fonts they have under those names answer; where none
  has a character it shows as an empty box.
- Scripts that join or reorder letters (Thai, Devanagari, Arabic) would not
  draw right: letters are placed one by one.
- The line that reports a refused setting carries its reason in the language
  that was in use when the game started.

## For developers

`crates/enginehook-text`: `t::NAME.get()` for a text without values,
`m::name(values...)` for one with values, both made by the build script from
`en.ftl`. A new text is one line in `en.ftl` (with a `#` note where its sense is
not plain) and its use in code; the test `no_text_is_unused` refuses one nobody
uses. Never build a sentence from pieces: give it values.
