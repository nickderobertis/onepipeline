# The commands that act for a person

- **`journeys` holds nothing to a time.** A slow board, check or approval is one that waits for
  the journey, so a command that returned is proven not to have waited. Never add a sleep or a
  bound in its place.
- **`measured::timed_host_actions` is `host-actions-e2e:timed`'s**, on main alone:
  `just host-actions-journey` runs it by hand. Every invocation is in the figure; never drop
  one, warm one up, or run the set again.
- **What a command leaves running is counted with it.** `World::finished` waits for it, by the
  store's own `finish.log`. A count read before that is a count of nothing.
- **The host is `tests/host_history`'s**: what hides a cost joins it there, and is asked for here.
- `front.py` answers what onevcs asks of repositories and hands a board's requests to
  `tests/e2e/github_world.py`. A question it does not know is a request it refuses, so a changed
  onevcs query fails here.
