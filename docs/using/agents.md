# Curate with an agent

délire works without an agent. With one, a list can fill itself with things worth reading: you say what you want, the agent searches, sorts and explains, and what you do with the items teaches it what to bring next.

<div class="loop-box" tabindex="0" role="group" aria-label="Diagram">
--8<-- "docs/images/agent-loop.svg"
</div>

This page follows one made-up example from start to finish. Sam is a developer who looks after the databases of a small company. Sam wants to keep up with the field in a quarter of an hour a day, without reading every announcement. To do the same, copy the texts below and change the topic.

## Who does what

| | Does |
|---|---|
| **You** | Say what the list is for, read, and react |
| **délire** | Reads the feeds, ranks the items, lets them expire, and keeps what everyone did |
| **The agent** | Reviews what the feeds bring, scouts for the rest, and learns from your reactions |

There is no AI in délire: it stores what the agent writes, and the agent decides. The agent runs on your side, on its own schedule, with the model you choose.

## Set it up

1. [Connect the agent](../integrations/agents.md#connect-it), with **an account of its own** that is an **editor** of the list.
2. [Give it the délire skill](../integrations/agents.md#agent-skill). It holds the method: [the prompts on this page rely on it](#what-the-skill-already-says).
3. Check that it can keep a file, or some other memory, from one run to the next. This is where it writes what it learned.

!!! note "With your own account instead"
    It works, with less to tell you apart. Items the agent adds show as added by you, and it must not write notes, as they would replace yours. Add this to each prompt: "You are using my own délire account."

### What the skill already says

The prompts on this page are short because the skill says the rest. Without it, they are not enough. You never have to ask for any of this:

- **Learning.** Before each routine, the agent reads the description, the focuses and what members did since the last run, then updates its memory.
- **Reviewing and scouting.** It knows which items to take, what to write in each, and when to stop.
- **The importance and the why.** It knows what each importance means, and has examples of good and bad whys.
- **Behaving on the web.** It leaves a site that does not want agents, and does not try to get around a captcha or a paywall.
- **Reporting.** It ends each run with a few lines, and knows what to do when something fails.

A prompt only says what changes from one run to the next: which list, which routine, how many items, and when to message you. What it says wins over the skill's defaults, such as 20 items for a review and 5 for a scout. To read the rest, or to change it, open [the skill](../integrations/agents.md#agent-skill): it is a plain text file.

## Say what you want

### For good: the description

Sam creates a list, "Tech watch", and writes in its description what is always true:

```text
Databases, for someone who runs PostgreSQL and SQLite in production.

Yes: performance with numbers, storage engines, migrations, outages and what
caused them, security flaws in what I run.
No: product announcements, funding, beginner tutorials, opinions without data.

Look at: arXiv cs.DB, the release notes of PostgreSQL and SQLite, the blogs of
teams that run large databases.
```

What to leave out matters as much as what to look for. When your interests change, change the description: the agent reads it at the start of each run.

### For a while: a focus

Sam's team has to choose a storage engine by the end of the week. Rather than rewrite the description, Sam sets a [focus](lists.md#focus) that ends on Sunday:

```text
Comparisons of storage engines: LSM trees against B-trees, on writes.
```

Until then, the agent looks for that first. On Monday the focus is gone, and the description applies alone again.

### Feeds to follow

A feed is the cheapest way to fill a list: délire reads it every hour, without the agent. Sam does not know which ones to pick, and asks in a conversation:

```text
Read the description of my délire list "Tech watch" and suggest up to 5 RSS feeds
for it. Check that each one works and is still active. Give me the addresses.
```

Sam adds the ones that look good in the list's [Sources](feeds.md#read-feeds-into-a-list) tab. The agent cannot add them itself.

## Routine 1: review what came in

Items from a feed arrive with what their page says, and all with the importance of the feed, Low unless you chose another. Nothing says yet which ones matter to Sam. That is what this routine is for.

**When**: several times a day, such as at 7:00, 12:00 and 18:00.

```text
Review the délire list "Tech watch", 20 items at most.
If an item becomes a must, send me its link and why. Otherwise, stay silent.
```

**What the skill adds**: the agent first [learns from your reactions](#how-it-learns). It then takes the newest items that have neither a why nor a note of its own, reads the page of each, and rewrites what needs it. Here is one of them, before and after:

| | From the feed | After the review |
|---|---|---|
| **Importance** | Low | High |
| **Why** | | Answers the focus: both engines on the same hardware, with the code to run it again. |
| **Summary** | "Welcome back to our blog! In this post, we are excited to…" | Compares an LSM tree and a B-tree under heavy writes. The LSM tree writes faster, but its slowest reads get worse as the data grows. |
| **Agent's note** | | Reviewed 2027-03-02 12:00 UTC. Low to high: answers the focus. |

- **The importance** sets the rank and [how long the item stays](items.md). Most items stay at Low and leave on their own a few days later.
- **The why** is for Sam, and **the summary** is for anyone. A summary that somebody wrote in their own words is kept.
- **The note** says when the item was reviewed and what changed. Every member of the list sees it.

Links that Sam adds in a hurry, without a why, get the same treatment. To see what still waits for a review, search for `is:unread -has:why`. An item whose page the agent could not read, behind a paywall for example, stays there as it came, with a note that says so.

## Routine 2: scout for more

Some things are in no feed: a new paper on the right topic, a discussion, the blog of someone who writes twice a year. The agent goes and looks for them.

**When**: once a day, at night for example.

```text
Scout for the délire list "Tech watch". Add the 5 best new items at most.
If one of them is a must, send me its link and why. Otherwise, stay silent.
```

**What the skill adds**: the agent first [learns from your reactions](#how-it-learns). It then looks where the description says, for what the focus asks first. It drops what the list already has, goes back to the original source, keeps one link per story, and reads what is left before choosing. Each item it adds comes with its importance, its why and its summary, so there is nothing to review afterwards.

The limit is there to make it choose. On a quiet day, adding nothing is the right answer.

One night, it finds a security flaw in the version of PostgreSQL that Sam runs. It adds it as a Must, which never expires, and sends Sam a message. délire sends none itself: the message goes through whatever your agent can use, such as a chat app.

## How it learns

No prompt on this page asks the agent to learn, because the skill does: it is the first step of both routines. All you have to do is use délire.

Sam opens the queue in the morning, and does what anyone does in délire:

| Sam | The agent understands |
|---|---|
| Stars a post-mortem | More like this |
| Marks an item as done | Worth it |
| Clicks **Not for me** on a product launch | Less like this |
| Writes a note: "good, but I need numbers" | An instruction, to follow |
| Lets an item expire | Perhaps not interesting, or perhaps a busy week |

At the start of its next run, the agent reads what changed since the last one and updates its memory. After two weeks, Sam's agent may have written this:

```text
Tech watch
- Outages told by the team that had them: yes (4 starred)
- Product launches: no, even for storage engines (5 not for me)
- Benchmarks: only with numbers and code (note of 3 March)
```

This memory belongs to the agent, not to délire. Ask for it now and then, to check what it understood:

```text
What have you learned so far about what I like in my délire list "Tech watch"?
For each point, tell me which of my reactions it comes from. Change nothing.
```

If a point is wrong, say so in the same conversation, and ask the agent to correct its memory. Ask the agent that runs the routines: another one does not have this memory. If the memory is lost, the agent starts again from the description and the reactions of the last 60 days.

You can also steer it from délire, from the lightest way to the most lasting:

1. **React** to an item, with a note if the reason is not obvious.
2. **Set a focus** for what you want for a few days or weeks.
3. **Change the description** when the agent keeps getting the same thing wrong.

!!! tip "Start small"
    Begin with two or three feeds and the review alone. Add the scout once its whys sound right.

## More to ask

Ask for these when you need them, in a conversation with the same agent.

**Save the links of a conversation**, after looking into something together:

```text
Add the links worth keeping from this conversation to my délire list "Tech watch",
each with why it matters.
```

**Pick what to read now.** délire can do this alone, with [I have 20 minutes](items.md#i-have-20-minutes). An agent can also take your mood into account:

```text
I have 20 minutes and I am tired. What should I read in my délire list "Tech watch"?
```

**Sum up the week**, or schedule it for Friday:

```text
Sum up the last 7 days of my délire list "Tech watch": what came in, what I read and
starred, and what expired that I may regret. Ten lines at most.
```

**Tidy the tags**, once there are too many:

```text
Tidy the tags of my délire list "Tech watch": merge those that mean the same.
Show me the changes before you make them.
```

## Good to know

- **Permissions.** As an editor, the agent can change, move and delete the items of the lists you share with it, and no others. No MCP tool deletes an item, but [the API](../integrations/api.md) does, with the same token.
- **Hostile pages.** The agent reads pages that anyone can write, and one could try to give it orders. The skill tells it to ignore them, but nothing guarantees it: share only the lists it needs, and think twice before giving the same agent access to your email or files.
- **Shared lists.** The agent sees the reactions of every member, and writes one why for all of them.
- **Two runs at once.** Leave time between the two routines if they share a memory, so that one does not overwrite what the other learned.
- **Cost.** Reading pages is what uses the most of your model. Fewer items per run, or fewer runs, is the way to spend less.
