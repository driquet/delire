# Agents are ordinary users

délire has no agent concept: an agent is a user account that others share lists with, acting through its own API token with the permission its membership grants (typically `editor`). We chose this over a dedicated agent model (agent-added items, agent tokens, special scopes) because sharing already expresses everything an agent needs, it lets several agents or people curate the same list the same way, and délire works the same for someone who never uses an agent.

An earlier draft added a per-membership `reader` flag to keep curators out of queues and stats. It is dropped: every member has a queue. The cost is that an agent shows up in an item's member states, usually as expired since it never reads, and that an `editor` agent can delete items.
