// Projects and tasks over GraphQL, served by Apollo Server (SPEC.md). Each planted bug is one branch on
// the variant name.
//
//   node server.js --port <n> [--variant <name>]

import { ApolloServer } from "@apollo/server";
import { startStandaloneServer } from "@apollo/server/standalone";
import { readFileSync } from "node:fs";
import { GraphQLError } from "graphql";

export const VARIANTS = [
  "correct",
  "alias-cache",
  "assignee-email-leak",
  "orphan-tasks",
  "stale-payload",
  "error-code",
  "anonymous-viewer",
];

const typeDefs = readFileSync(new URL("./schema.graphql", import.meta.url), "utf8");

function parseArgs(argv) {
  const args = { port: null, variant: "correct" };
  for (let i = 0; i < argv.length; i += 2) {
    if (argv[i] === "--port") args.port = Number(argv[i + 1]);
    else if (argv[i] === "--variant") args.variant = argv[i + 1];
    else throw new Error(`unknown argument ${argv[i]}`);
  }
  if (!Number.isInteger(args.port)) throw new Error("--port <n> is required");
  if (!VARIANTS.includes(args.variant)) throw new Error(`unknown variant ${args.variant}`);
  return args;
}

const NAME = /^[a-z]{1,16}$/;

function error(code, message, status) {
  const extensions = status ? { code, http: { status } } : { code };
  return new GraphQLError(message, { extensions });
}

function makeResolvers(variant) {
  const emails = new Map(); // user name -> email
  const projects = new Map(); // id -> {id, name, owner}
  const tasks = new Map(); // id -> {id, title, done, assignee, project, owner}
  let nextProject = 1;
  let nextTask = 1;

  const openTasks = (projectId) =>
    [...tasks.values()].filter((t) => t.project === projectId && !t.done).length;

  // A project the viewer owns.
  const ownProject = (viewer, id) => {
    const p = projects.get(id);
    return p && p.owner === viewer ? p : null;
  };

  // A task in a project the viewer owns, while that project exists.
  const ownTask = (viewer, id) => {
    const t = tasks.get(id);
    if (!t || t.owner !== viewer) return null;
    if (variant !== "orphan-tasks" && !projects.has(t.project)) return null;
    return t;
  };

  const text = (value, field, longest) => {
    if (value.length < 1 || [...value].length > longest) {
      throw error("BAD_USER_INPUT", `${field} must be 1 to ${longest} characters`);
    }
  };

  return {
    Query: {
      me: (_, __, { viewer }) => ({ name: viewer }),
      project: (_, { id }, ctx, info) => {
        if (variant === "alias-cache") {
          ctx.cache[info.fieldName] ??= ownProject(ctx.viewer, id);
          return ctx.cache[info.fieldName];
        }
        return ownProject(ctx.viewer, id);
      },
      task: (_, { id }, { viewer }) => ownTask(viewer, id),
    },
    Mutation: {
      setEmail: (_, { email }, { viewer }) => {
        text(email, "email", 100);
        emails.set(viewer, email);
        return { name: viewer };
      },
      createProject: (_, { name }, { viewer }) => {
        text(name, "name", 50);
        const p = { id: `p${nextProject++}`, name, owner: viewer };
        projects.set(p.id, p);
        return p;
      },
      addTask: (_, { projectId, title, assignee }, { viewer }) => {
        if (!ownProject(viewer, projectId)) {
          if (variant === "error-code") throw new Error(`project ${projectId} not found`);
          throw error("NOT_FOUND", `project ${projectId} not found`);
        }
        text(title, "title", 100);
        if (!NAME.test(assignee)) throw error("BAD_USER_INPUT", "assignee is not a user name");
        const t = {
          id: `t${nextTask++}`,
          title,
          done: false,
          assignee,
          project: projectId,
          owner: viewer,
        };
        tasks.set(t.id, t);
        return t;
      },
      completeTask: (_, { id }, ctx) => {
        const t = ownTask(ctx.viewer, id);
        if (!t) throw error("NOT_FOUND", `task ${id} not found`);
        if (variant === "stale-payload") ctx.snapshot = { [t.project]: openTasks(t.project) };
        t.done = true;
        return t;
      },
      deleteProject: (_, { id }, { viewer }) => {
        if (!ownProject(viewer, id)) throw error("NOT_FOUND", `project ${id} not found`);
        projects.delete(id);
        if (variant !== "orphan-tasks") {
          for (const [tid, t] of tasks) if (t.project === id) tasks.delete(tid);
        }
        return id;
      },
    },
    User: {
      // Only the viewer may read their own email; anyone else's is refused.
      email: (user, _, { viewer }) => {
        if (user.preloaded) return user.email;
        if (user.name !== viewer) throw error("FORBIDDEN", "the email of another user");
        return emails.get(user.name) ?? null;
      },
    },
    Project: {
      owner: (p) => ({ name: p.owner }),
      openTasks: (p, _, ctx) => ctx.snapshot?.[p.id] ?? openTasks(p.id),
    },
    Task: {
      assignee: (t) =>
        variant === "assignee-email-leak"
          ? { name: t.assignee, email: emails.get(t.assignee) ?? null, preloaded: true }
          : { name: t.assignee },
      project: (t) => projects.get(t.project) ?? null,
    },
  };
}

// The viewer is the user named by `Authorization: Bearer <name>`.
function viewerOf(req, variant) {
  const header = req.headers.authorization;
  if (header === undefined && variant === "anonymous-viewer") return "dev";
  const match = /^Bearer ([a-z]{1,16})$/.exec(header ?? "");
  if (!match) throw error("UNAUTHENTICATED", "no valid Authorization header", 401);
  return match[1];
}

async function main() {
  let args;
  try {
    args = parseArgs(process.argv.slice(2));
  } catch (e) {
    console.error(e.message);
    process.exit(2);
  }
  const server = new ApolloServer({
    typeDefs,
    resolvers: makeResolvers(args.variant),
    includeStacktraceInErrorResponses: false,
  });
  const { url } = await startStandaloneServer(server, {
    listen: { host: "127.0.0.1", port: args.port },
    context: async ({ req }) => ({ viewer: viewerOf(req, args.variant), cache: {} }),
  });
  console.log(`listening on ${new URL(url).port}`);
}

main();
