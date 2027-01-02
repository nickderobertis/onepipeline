# The commands that act for a person

- **`journeys` holds nothing to a time.** A slow board, check or approval is one that waits for
  the journey, so a command that returned is proven not to have waited. Never add a sleep or a
  bound in its place. What the product itself gives a bounded wait is asked `until` it happens,
  of something new each time. Nor is quiet a sign that a driver is done: `World::written_back`.
- **`measured::timed_host_actions` is `host-actions-e2e:timed`'s**, on main alone:
  `just host-actions-journey` runs it by hand. Every invocation is in the figure; never drop
  one, warm one up, or run the set again.
- **What a command leaves running is counted with it.** `World::finished` waits for it, by the
  store's own `finish.log`. A count read before that is a count of nothing.
- **The host is `tests/host_history`'s**: what hides a cost joins it there, and is asked for here.
- A question `front.py` refuses is a changed onevcs query. Teach it that one; never have it
  answer what it does not know.
