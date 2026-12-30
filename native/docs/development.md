# Development

How to work on a change, from the question to the finished commit. Read
[Architecture](architecture.md) first for the terms. The rules a change must meet
are in [Contributing](../CONTRIBUTING.md).

## The steps

1. **Say what "done" means.** Name the resource, what fills it, who uses it
   first, when it is released, and one case that must fail. Choose the smallest
   test that can tell right from wrong.
2. **Use what is already known.** Read the comments at the top
   of the seam's module. A fact about the title is valid only for the same game
   version. A result from a run is valid only for the same scene, settings
   and code.
3. **Find the missing fact.** If two sources disagree, find out which is right
   before you change behaviour. The table below shows what evidence is enough.
4. **Write the PC version.** Keep the engine's algorithm above the seam. Write
   the failure and release paths together with the normal one.
5. **Check it.** Run the tests of the crate you changed and the checks in
   [Contributing](../CONTRIBUTING.md#before-you-send-a-change). If the change
   affects the running game, test it there.
6. **Write down the result.** Put the facts and their evidence in the pull request,
   and the ones the code depends on in its comments. Say what is still open.

If the same approach fails four or five times, change the approach.

## How much evidence is enough

| Change or question | Evidence |
|---|---|
| Documentation, tools, refactoring | The links and tests that it touches. No need to start the game |
| Code that does not depend on the title | Tests, including a case that must fail |
| A new title address, field or function | A check in the running game, on the same game version. Never guess an offset |
| Why the running game decides something | A measurement that only reads and changes nothing |
| Resource lifetime, GPU synchronisation | Tests of the rules, then a run with the real code |
| Something that worked before | A comparison with the last good build, in the same scene |

## Example: a texture read from a file

The work starts with a request for a known file range. It ends when a shader has
read the finished texture and the texture can be released. Check that the size
fits, load it, and follow the completion. Then test a file that is too short, a
completion that arrives late, the same request twice, and a release while the load
is still running.

A texture that exists but is empty does not meet this goal. A run without a crash
does not either.

## Review

Ask for a second reader when a change touches memory ownership, unsafe interfaces
to the title or GPU synchronisation, or when the same bug has come back.
