# Errors

Reading refusals, guarding edits, and recovering safely when something goes wrong.

## The error object

A refusal exits 1 with empty stdout and one JSON object on stderr: `ok` false, `version`, and `error`. A leading exclamation mark indicates expected failure:

```sh
! phyzome edit song.json '{"op":"set","layer":"bass","param":"drive","value":1.4}'
```

Ordinary batches report each failing op (from zero). Later ops see only successful predecessors. Malformed JSON, unreadable numbers, limits and standalone `harmony` rules can stop the request first.

Successful `diff` and `edit` may include `warnings` for ineffective controls.

## Guarded edits

Preflight every edit with `phyzome diff FILE JSON`. It checks without writing and reports the same validation errors as `edit` for ordinary invalid requests. `phyzome schema edit OP` gives each op's shape.

1. `phyzome inspect FILE --revision` gives the project and its `revision`.
2. `phyzome diff FILE JSON` previews an edit: `changes` lists each path with `before` and after, and `revision` identifies the file it was computed on. A no-op has an empty `changes` array and no `before` row.
3. `phyzome edit FILE JSON --if-match REVISION` applies it only if the file is still that revision.

Stale? Inspect and reconsider; never just refresh the hash. A refused op rejects the entire batch. Successful validation cannot guarantee a later save.

## Undo safely

- `edit`, `undo`, `redo`, `take restore` and `take mix` answer with `changed` and the new `revision`. Undo only a change that said `changed` true.
- `phyzome undo FILE --if-match REVISION`, with the revision that change returned, undoes exactly that change.
- Undo restores the score only. Audio already written stays as it is; render again.

## When a response is lost

If writing the response fails after the command succeeded, the error object has `completed` true; if the reader had closed the pipe, the command exits 0 with nothing written. Either way the change was made: do not repeat it. Inspect the project or output first, as after an interrupted command.

## Files

- `render` writes into a new folder; it replaces only a complete earlier export of its own.
- Each project keeps hidden history beside it (undo, redo, takes). Copy all of it with the file, and work on a copy of anyone else's project.
- PHYZOME locks a project while writing it; if another PHYZOME is busy with it, try again when it is done.

## Common refusals

| Refusal mentions | Usual cause | Fix |
| --- | --- | --- |
| `unknown field` | a misspelled or unsupported key | compare with `phyzome schema NAME` |
| `must be in` | a value outside its limits | use a value inside the range shown |
| `unknown layer` | the id is not in this project | `phyzome inspect FILE` for the real ids |
| a lock's id | an edit would change a protected part | ask before `unlock` |
| `duplicate writer` | a lane or gesture already drives that control | remove it first, in the same batch |
| `already exists` | the command cannot replace this output as requested | choose a new name; see `phyzome guide delivery` for verified replacements |
| `history from an earlier project` | a project was deleted by hand and its hidden undo, redo or takes files remain | choose another name, or remove the files the message names if that project is really gone |
| `inside an export` | an output path inside a folder `render` wrote | write beside that folder, not in it |

Deeper: `phyzome guide takes`, `phyzome guide memory`, `phyzome guide contract`.
