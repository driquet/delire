# No curation logic on the server

The first draft had an unread cap with a "bump" rule and a server-stored taste profile condensed from feedback. Both are dropped: délire stores items and each member's status, favourite and note, and exposes them; deciding how much to add, how to score, and what to learn is the curator's job, a person's or an agent's. An agent that sees a full queue can choose to add nothing. This keeps the server simple and agent-agnostic, at the cost of every agent reimplementing its own discipline and memory.
