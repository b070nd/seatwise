# Recipes

[← docs](README.md) · [README](../README.md)

Everyday situations, and the commands for each.

**A second client starts Monday.** You want its sessions to never see the first client's code:

```sh
seat add globex --from acme           # same skills and settings, its own login
seat login globex
seat link globex ~/code/globex
git clone https://git.example.com/globex/api.git ~/code/globex/api
```

Then add `enforcement = "strict"` to the globex seat in the config:

```sh
seat install-hooks globex
cd ~/code/globex/api && claude-globex
```

**You typed `claude-personal` in a client repo out of habit.** Under `strict` the session doesn't start, and the error
names the right command (`Use: seat run acme`). Under `warn` it starts with a warning, and the session asks you first
before touching any file in another seat's folders.

**Your browser had the wrong account open when you signed in.** The seat is now signed into your personal org:

```console
$ seat list
SEAT         ...  IDENTITY  ENFORCE  ...
acme (work)  ...  WRONG     strict   ...
```

Under `strict` the seat refuses to start, and its hooks block prompts until you fix it:

```sh
seat login acme          # sign in again, this time to the client's org
seat list                # IDENTITY: ok
```

**Your IDE's Claude panel used the wrong subscription.** The IDE starts `claude` from PATH, not through your shell:

```sh
seat shim install
seat doctor              # check that the shim is the `claude` found first
```

**An agent orchestrator runs workers across your repos.** Before each worker starts, the orchestrator asks seatwise
which seat owns the checkout and starts that seat:

```sh
seat owner "$CHECKOUT" --json          # read "run_seat"
seat run "$SEAT" -p "$TASK"            # exit 3: refused by the guard; don't retry on another seat
```

**You're leaving a client.** Keep the config for invoices and questions, but make sure nothing can start on it:

```sh
seat disable acme
seat link none ~/code/acme             # closed to every seat; or remove the entry: seat unlink ~/code/acme
```

**Something feels off.** Start with these three:

```sh
seat doctor              # setup problems, each with its fix
seat log                 # what the guard stepped in on
seat explain             # why this folder's sessions run the way they do
```
