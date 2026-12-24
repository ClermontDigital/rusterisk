# Scripts for the host

Three scripts that replace one container of an installation that runs with `docker compose`. They
lie in `/etc/rusterisk` beside `compose.yaml` and `.env`, and root types them.

    ./update-server NAME@sha256:...    a new server, which is on trial first
    ./back-server                      the server and the data from before, while the new one is on trial
    ./back-server restore              the same, after the pages were open
    ./replace engine|phones|web|certificates NAME@sha256:...

Each stops at the first line that fails, says which line that was, and what to type next. An image
is always a name with its digest.

**They are not for use yet,** and each says so in its second line. That line stays until both of
these are done:

- The server has the commands that they call, and looks for the file that says that it is on
  trial. "Installation, updates and backups" in [the contract](../docs/ARCHITECTURE.md) says what
  each command has to do.
- They have run with the real server and the real engine.

## Trying them

    deploy/try.sh           every way through the three scripts
    deploy/try.sh breaks    takes each rule out once, in a copy, and expects the checks to notice

`try.sh` needs bash and nothing else. It puts stand-ins for `docker`, `sync`, `ln` and `cp` in front
of the real ones, so nothing is started and nothing outside a new folder below `$TMPDIR` is
written. It stops each script after every line as a power cut would, lets each command fail, stops
it by hand at every `sync`, and then goes the way that the script names. A line that begins with
`WRONG` means that this way did not lead to a good end.

All right there does not mean that the scripts may be used: the stand-ins only do what their
authors expect of `docker`.
