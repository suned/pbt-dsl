"""Checks the projects corpus entry itself, not the framework.

Every minimal case in expected.json is replayed against a fresh server and compared step by step with a
small model of SPEC.md. The correct variant must agree with the model on every case; each bug variant must
first disagree at the step and with the response that expected.json records.

Each op sends one GraphQL operation with a fixed selection (OPERATIONS) as the step's `viewer`, or with no
`Authorization` header when the viewer is null. Steps name projects and tasks by the step that created
them: `"project": "project#0"` is the project of the first `create_project`, `"task#0"` the task of the
first `add_task`, and other text is an id as it is, such as `"none"` for one never issued. A created id is "new" in an expected response: any id not returned before.
An error is compared by its `path` and `extensions` only, since SPEC.md leaves its message open.
"""

import http.client
import json
import re
import subprocess
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
MANIFEST = json.loads((HERE / "expected.json").read_text())
BUGS = {name: v for name, v in MANIFEST["variants"].items() if v["violation"] is not None}
SERVER = (HERE / "server.js").read_text()
VARIANTS = re.findall(r'^  "([a-z-]+)",$', SERVER.split("export const VARIANTS = [")[1].split("];")[0], re.M)

USER = "{ name email }"
PROJECT = "{ id name owner { name } openTasks }"
TASK = "{ id title done assignee { name } project { id openTasks } }"
OPERATIONS = {
    "me": ("query { me %s }" % USER, []),
    "set_email": ("mutation($email: String!) { setEmail(email: $email) %s }" % USER, ["email"]),
    "create_project": ("mutation($name: String!) { createProject(name: $name) %s }" % PROJECT, ["name"]),
    "add_task": (
        "mutation($project: ID!, $title: String!, $assignee: String!) {"
        " addTask(projectId: $project, title: $title, assignee: $assignee)"
        " { id title done assignee { name email } project { id openTasks } } }",
        ["project", "title", "assignee"],
    ),
    "complete_task": ("mutation($task: ID!) { completeTask(id: $task) %s }" % TASK, ["task"]),
    "delete_project": ("mutation($project: ID!) { deleteProject(id: $project) }", ["project"]),
    "get_project": ("query($project: ID!) { project(id: $project) %s }" % PROJECT, ["project"]),
    "get_task": ("query($task: ID!) { task(id: $task) %s }" % TASK, ["task"]),
    "two_projects": (
        "query($a: ID!, $b: ID!) { a: project(id: $a) { id name } b: project(id: $b) { id name } }",
        ["a", "b"],
    ),
}


def error(code: str, *path: str) -> dict:
    return {"path": list(path), "extensions": {"code": code}} if path else {"extensions": {"code": code}}


def ok(data: dict) -> dict:
    return {"status": 200, "body": {"data": data}}


def refused(field: str, code: str) -> dict:
    return {"status": 200, "body": {"data": None, "errors": [error(code, field)]}}


UNAUTHENTICATED = {"status": 401, "body": {"errors": [error("UNAUTHENTICATED")]}}


def is_name(v: object) -> bool:
    return isinstance(v, str) and re.fullmatch(r"[a-z]{1,16}", v) is not None


def is_text(v: str, longest: int) -> bool:
    return 1 <= len(v) <= longest


class Model:
    """The state SPEC.md describes, and the response it requires for each step."""

    def __init__(self) -> None:
        self.emails: dict[str, str] = {}
        self.projects: dict[str, dict] = {}  # id -> {"name", "owner"}
        self.tasks: dict[str, dict] = {}  # id -> {"title", "done", "assignee", "project"}
        self.created: dict[str, list[str]] = {"project": [], "task": []}  # ids by creating step
        self.issued: set[str] = set()

    def id(self, kind: str, ref: str) -> str:
        if ref.startswith(f"{kind}#"):
            return self.created[kind][int(ref.split("#")[1])]
        return ref

    def own_project(self, viewer: str, id: str) -> dict | None:
        p = self.projects.get(id)
        return p if p and p["owner"] == viewer else None

    def own_task(self, viewer: str, id: str) -> dict | None:
        t = self.tasks.get(id)
        return t if t and self.own_project(viewer, t["project"]) else None

    def open_tasks(self, project: str) -> int:
        return sum(1 for t in self.tasks.values() if t["project"] == project and not t["done"])

    def user(self, viewer: str, name: str, path: list[str], errors: list) -> dict:
        if name == viewer:
            return {"name": name, "email": self.emails.get(name)}
        errors.append(error("FORBIDDEN", *path, "email"))
        return {"name": name, "email": None}

    def project(self, id: str) -> dict:
        p = self.projects[id]
        return {"id": id, "name": p["name"], "owner": {"name": p["owner"]}, "openTasks": self.open_tasks(id)}

    def task(self, id: str) -> dict:
        t = self.tasks[id]
        return {
            "id": id,
            "title": t["title"],
            "done": t["done"],
            "assignee": {"name": t["assignee"]},
            "project": {"id": t["project"], "openTasks": self.open_tasks(t["project"])},
        }

    def expect(self, s: dict) -> dict:
        op, viewer = s["op"], s["viewer"]
        if viewer is None or not is_name(viewer):
            return UNAUTHENTICATED
        if op == "me":
            return ok({"me": {"name": viewer, "email": self.emails.get(viewer)}})
        if op == "set_email":
            if not is_text(s["email"], 100):
                return refused("setEmail", "BAD_USER_INPUT")
            self.emails[viewer] = s["email"]
            return ok({"setEmail": {"name": viewer, "email": s["email"]}})
        if op == "create_project":
            if not is_text(s["name"], 50):
                return refused("createProject", "BAD_USER_INPUT")
            return ok({"createProject": {"id": "new", "name": s["name"], "owner": {"name": viewer}, "openTasks": 0}})
        if op == "add_task":
            project = self.id("project", s["project"])
            if not self.own_project(viewer, project):
                return refused("addTask", "NOT_FOUND")
            if not is_text(s["title"], 100) or not is_name(s["assignee"]):
                return refused("addTask", "BAD_USER_INPUT")
            errors: list = []
            task = {
                "id": "new",
                "title": s["title"],
                "done": False,
                "assignee": self.user(viewer, s["assignee"], ["addTask", "assignee"], errors),
                "project": {"id": project, "openTasks": self.open_tasks(project) + 1},
            }
            body: dict = {"data": {"addTask": task}}
            if errors:
                body["errors"] = errors
            return {"status": 200, "body": body}
        if op == "complete_task":
            id = self.id("task", s["task"])
            if not self.own_task(viewer, id):
                return refused("completeTask", "NOT_FOUND")
            self.tasks[id]["done"] = True
            return ok({"completeTask": self.task(id)})
        if op == "delete_project":
            id = self.id("project", s["project"])
            if not self.own_project(viewer, id):
                return refused("deleteProject", "NOT_FOUND")
            del self.projects[id]
            self.tasks = {k: t for k, t in self.tasks.items() if t["project"] != id}
            return ok({"deleteProject": id})
        if op == "get_project":
            id = self.id("project", s["project"])
            return ok({"project": self.project(id) if self.own_project(viewer, id) else None})
        if op == "get_task":
            id = self.id("task", s["task"])
            return ok({"task": self.task(id) if self.own_task(viewer, id) else None})
        if op == "two_projects":
            a, b = self.id("project", s["a"]), self.id("project", s["b"])
            pick = lambda id: {"id": id, "name": self.projects[id]["name"]} if self.own_project(viewer, id) else None
            return ok({"a": pick(a), "b": pick(b)})
        raise ValueError(f"unknown op {op!r}")

    def agrees(self, s: dict, expected: dict, observed: dict) -> bool:
        """Whether `observed` is a response SPEC.md allows, and if so, updates the model with it."""
        field = {"create_project": "createProject", "add_task": "addTask"}.get(s["op"])
        data = expected["body"].get("data")
        if field is None or not data:
            return expected == observed
        try:
            id = observed["body"]["data"][field]["id"]
        except (KeyError, TypeError):
            return False
        if not isinstance(id, str) or id in self.issued:
            return False
        result = {**data[field], "id": id}
        if observed != {**expected, "body": {**expected["body"], "data": {field: result}}}:
            return False
        self.issued.add(id)
        if field == "createProject":
            self.created["project"].append(id)
            self.projects[id] = {"name": s["name"], "owner": s["viewer"]}
        else:
            self.created["task"].append(id)
            self.tasks[id] = {
                "title": s["title"],
                "done": False,
                "assignee": s["assignee"],
                "project": result["project"]["id"],
            }
        return True


def normalise(body: dict) -> dict:
    """Keeps only the parts of each error that SPEC.md specifies."""
    if "errors" in body:
        body["errors"] = [{k: e[k] for k in ("path", "extensions") if k in e} for e in body["errors"]]
    return body


class Server:
    def __init__(self, variant: str) -> None:
        argv = ["node", "server.js", "--port", "0", "--variant", variant]
        self.proc = subprocess.Popen(argv, cwd=HERE, stdout=subprocess.PIPE, text=True)
        line = self.proc.stdout.readline()
        if not line.startswith("listening on "):
            self.close()
            raise RuntimeError(f"server did not start: {line!r}")
        self.port = int(line.split()[-1])

    def step(self, s: dict, model: Model) -> dict:
        document, params = OPERATIONS[s["op"]]
        kinds = {"project": "project", "a": "project", "b": "project", "task": "task"}
        variables = {p: model.id(kinds[p], s[p]) if p in kinds else s[p] for p in params}
        headers = {"Content-Type": "application/json"}
        if s["viewer"] is not None:
            headers["Authorization"] = f"Bearer {s['viewer']}"
        body = json.dumps({"query": document, "variables": variables})
        conn = http.client.HTTPConnection("127.0.0.1", self.port, timeout=5)
        try:
            conn.request("POST", "/graphql", body=body, headers=headers)
            resp = conn.getresponse()
            return {"status": resp.status, "body": normalise(json.loads(resp.read()))}
        finally:
            conn.close()

    def close(self) -> None:
        self.proc.terminate()
        self.proc.wait(timeout=5)
        self.proc.stdout.close()


def replay(variant: str, case: list[dict]) -> tuple[int, dict, dict] | None:
    """Returns (step, expected, observed) for the first disagreement with the model, or None."""
    model, sut = Model(), Server(variant)
    try:
        for i, s in enumerate(case):
            observed = sut.step(s, model)
            expected = model.expect(s)
            if not model.agrees(s, expected, observed):
                return i, expected, observed
        return None
    finally:
        sut.close()


def step(op: str, viewer: str | None = "ada", **args: object) -> dict:
    """A step; an integer project or task is the one created by that `create_project` or `add_task`."""
    for kind, names in (("project", ("project", "a", "b")), ("task", ("task",))):
        for n in names:
            if isinstance(args.get(n), int):
                args[n] = f"{kind}#{args[n]}"
    return {"op": op, "viewer": viewer, **args}


class ProjectsCorpusTest(unittest.TestCase):
    def test_manifest_lists_every_variant(self) -> None:
        self.assertEqual(set(MANIFEST["variants"]), set(VARIANTS))

    def test_correct_variant_agrees_with_model_on_every_minimal_case(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(case=name):
                self.assertIsNone(replay("correct", bug["minimal_case"]))

    def test_each_bug_variant_fails_as_expected(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                f = bug["failure"]
                self.assertEqual(replay(name, bug["minimal_case"]), (f["step"], f["expected"], f["observed"]))

    def test_minimal_case_ends_at_the_failing_step(self) -> None:
        for name, bug in BUGS.items():
            with self.subTest(variant=name):
                self.assertEqual(bug["failure"]["step"], len(bug["minimal_case"]) - 1)

    def test_a_session_on_the_correct_variant(self) -> None:
        """Behaviour the minimal cases do not cover: two viewers, emails, and refusals of each kind."""
        case = [
            step("me"),
            step("set_email", email="ada@example.com"),
            step("me"),
            step("set_email", "bob", email="b" * 100),
            step("set_email", "bob", email=""),
            step("set_email", "bob", email="b" * 101),
            step("create_project", name="é" * 50),
            step("create_project", name=""),
            step("create_project", name="x" * 51),
            step("create_project", "bob", name="theirs"),
            step("get_project", project=0),
            step("get_project", "bob", project=0),
            step("get_project", project=1),
            step("two_projects", a=0, b=1),
            step("two_projects", "bob", a=0, b=1),
            step("add_task", project=0, title="mine", assignee="ada"),
            step("add_task", project=0, title="theirs", assignee="bob"),
            step("add_task", project=1, title="x", assignee="ada"),
            step("add_task", project="none", title="", assignee="ada"),
            step("add_task", project=0, title="", assignee="ada"),
            step("add_task", project=0, title="t" * 101, assignee="ada"),
            step("add_task", project=0, title="x", assignee="Ada"),
            step("add_task", project=0, title="x", assignee="a" * 17),
            step("add_task", project=0, title="t" * 100, assignee="a" * 16),
            step("get_task", task=0),
            step("get_task", "bob", task=0),
            step("complete_task", task=0),
            step("complete_task", task=0),
            step("complete_task", "bob", task=1),
            step("complete_task", task="none"),
            step("get_project", project=0),
            step("delete_project", "bob", project=0),
            step("delete_project", project=0),
            step("delete_project", project=0),
            step("get_project", project=0),
            step("get_task", task=1),
            step("complete_task", task=1),
            step("me", None),
            step("me", "Ada"),
            step("me", ""),
        ]
        self.assertIsNone(replay("correct", case))

    def test_unknown_variant_is_rejected(self) -> None:
        result = subprocess.run(["node", "server.js", "--port", "0", "--variant", "bogus"], cwd=HERE, capture_output=True)
        self.assertNotEqual(result.returncode, 0)


if __name__ == "__main__":
    unittest.main()
