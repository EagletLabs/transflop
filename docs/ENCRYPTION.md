# Encryption

Transflop encrypts what people send before it is written to the disk, with a key per person that is made by
itself. Nobody has to switch it on, and it can't be switched off. The code is `crates/server/src/sealed.rs`.

## What it protects, and what not

It protects the disk and its backups. Whoever gets hold of the data folder without the master key can't read files,
their names, titles, messages, texts, or who sent them, and doesn't find their links.

They can see:

- how many people, transfers and files there are, roughly how big each file is, and when they changed;
- the made-up words that name folders and files. They open nothing: a transfer's folder is called after a digest of the
  word that is in its link;
- how many events are in the log of each month. Not who did what: every line of it is sealed. (With OpenTelemetry
  also how many of them were sent.)

It does **not** protect against:

- **whoever runs the server**: the server has the master key while it runs, so it can open everything;
- someone who has a link and what it asks for (a password, a sign-in);
- someone who can write in the data folder and puts back an older copy of a whole note or file. A single changed,
  moved or missing block is refused; an older state that was right once is not recognised;
- someone who can read what goes to an OpenTelemetry collector, when there is one: the log of who did what is sent there
  as it is, with names and titles ([CONFIGURATION.md](CONFIGURATION.md#opentelemetry)).

On the way between browser and server it is HTTPS that protects, not this.

## The master key

32 random bytes, written as base64:

```sh
openssl rand -base64 32
```

Give it to the server as a file, outside the data folder: `TRANSFER_ENCRYPTION_KEY_FILE=/run/secrets/transfer-key`.
Without it, or with something else in that file, the server doesn't start.

**Losing the key loses everything.** There is no other way in. Keep a copy somewhere else than the server and its
backups: a backup that has the key beside it protects nothing.

With `TRANSFER_DEV_USER` (tests and building only) the server makes a key itself, `dev.key` in the data folder, and
says so. A key beside what it locks protects nothing.

The data folder has a mark of the key, `key-mark.json`: something the key sealed, not the key. Started with another
key the server stops and says why, before it changes anything.

## Changing the master key

1. Make a new key. Give it as `TRANSFER_ENCRYPTION_KEY_FILE`, and the one of before as
   `TRANSFER_ENCRYPTION_OLD_KEY_FILE`.
2. Start the server. New things are sealed with the new key, the old one only opens. At the start people's keys and
   the notes are moved; files are not written again, so it is quick.
3. When the server says that everything is moved, take `TRANSFER_ENCRYPTION_OLD_KEY_FILE` away.

Stopped half way, it goes on at the next start. Until everything is moved the server doesn't start without the old
key. Going back is possible in the same way: exchange the two.

Backups made before the change still need the old key. Someone who had the old key and a copy of the data folder can
still open that copy; a new key can't change that. Notes and people sealed after the change are closed to them.

## Replacing a person's key

"Replace my key" makes a new key for a person and locks the keys of their files with it again. The files themselves
stay as they are, so it is quick. The old key is kept until every file's key is locked with the new one; broken off
half way, the server finishes it at the next start.

A file's own key stays the same. Someone who already had the person's old key *and* a copy of the notes, opened, keeps
access to a copy of those files; not to files sent afterwards.

## The format

Everything is AES-256-GCM, with a nonce of 12 random bytes and a tag of 16. "Bound to" is the associated data: it is
checked, not hidden. Numbers are eight bytes, big end first.

| What | Locked with | Bound to |
| --- | --- | --- |
| A person's key | the master key | `a person's key` |
| A small thing: a note, a profile, a line of the log | the master key | `small: ` and its place, such as `user <id>` |
| The mark | the master key | `the master key's mark` |
| A file's key | its owner's key | `a file's key` |
| A block of a file | the file's key | the block's number (from 0), then the file's name on the disk |

**Keys and small things**: one byte `1` (the version), the nonce, the encrypted bytes, the tag. Keys are 32 random
bytes, and are kept as the base64 of this. A person's key is in their profile and a file's key in its transfer's note,
so those are sealed twice.

**Files**: no header, only blocks. Each holds 65536 bytes, the last one what is left:

| Bytes of a block | What |
| --- | --- |
| 0–11 | The nonce |
| 12– | The encrypted bytes, as many as there were |
| the last 16 | The tag |

So a file of *n* bytes takes *n* + 28 × ⌈*n* / 65536⌉ bytes, an empty one none, and block *b* starts at *b* × 65564:
a download can start anywhere without reading what is before it. The file's size is in the sealed note. A file of
another length than that size gives is refused, so one without its last blocks is noticed.

**Uploads** go on where they stopped. Only whole blocks are written; half a block that came in is dropped and sent
again. A block that was half written when the server stopped is cut off at the next piece. A block that is sent again
gets a new nonce: with a counted one, two versions of a block would share it, which gives both away.

**In memory** keys are wiped when they are no longer used, as far as a program can: the system may have copied memory
to a swap file before that. Turn swap off, or encrypt it.
