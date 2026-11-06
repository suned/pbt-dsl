// Projects and tasks over GraphQL, served by Apollo Server (SPEC.md).
service projects {
  image = "node:22-alpine@sha256:fe4f6d74e20370acb04ad889077d14d0f64a9c8ea6a42bc60cddf1e844699914"
  layer "." at "/sut"
  workdir = "/sut"
  command = ["node", "server.js", "--port", "{api}"]
  ready_timeout = 20s

  platform server {
    port api = 4000
  }
}

protocol graphql {
  schema = "schema.graphql"
}

// Each user's email, once they set one; each project's owner, while it exists, its name and its number of
// open tasks; and every task, which stays here when its project is deleted, so a task is visible only while
// its project is in `owner`.
state emails = empty map
state owner = empty map
state names = empty map
state open = empty map
state tasks = empty map

// Every id the service returned, and the projects and tasks ever created.
state issued = empty set
state made_projects = empty set
state made_tasks = empty set

// Usually a user who has acted already in the test case, so that one user's actions follow each other.
random viewers = earlier viewers or "ada" or "bob"
random user_names = text matching /[a-z]{1,16}/
random assignees = user_names or invalid user_names
random project_names = text with length between 1 and 50
random titles = text with length between 1 and 100
random email_texts = text with length between 1 and 100

// Any text a variable of type `String!` accepts, as far as these values go.
random strings = text with length between 0 and 200
random project_ids = one of made_projects or "none"
random task_ids = one of made_tasks or "none"

action me(viewer from viewers) {
  do graphql """query { me { name email } }""" to projects.api with
    headers {"Authorization": "Bearer {viewer}"}
  when viewer in emails -> {
    expect response with status 200, data {"me": {"name": viewer, "email": emails[viewer]}}
  }
  otherwise             -> {
    expect response with status 200, data {"me": {"name": viewer, "email": null}}
  }
}

// A request without the header is refused before it is executed.
action anonymous() {
  do graphql """query { me { name } }""" to projects.api
  expect response with status 401, errors [{"extensions": {"code": "UNAUTHENTICATED"}, ...}]
}

action set_email(viewer from viewers, email from email_texts or invalid email_texts) {
  do graphql """
    mutation($email: String!) {
      setEmail(email: $email) { name email }
    }
  """ to projects.api with variables {"email": email}, headers {"Authorization": "Bearer {viewer}"}
  // Text of the wrong length is refused by the service, anything else by Apollo; both are bad input.
  when email not in strings     -> {
    expect response with status 400, errors [{"extensions": {"code": "BAD_USER_INPUT"}, ...}, ...]
  }
  when email not in email_texts -> {
    expect response with
      status 200,
      data null,
      errors [{"extensions": {"code": "BAD_USER_INPUT"}, ...}]
  }
  otherwise                     -> {
    expect response with status 200, data {"setEmail": {"name": viewer, "email": email}}
    afterwards emails[viewer] becomes email
  }
}

action create_project(viewer from viewers, name from project_names) {
  do graphql """
    mutation($name: String!) {
      createProject(name: $name) { id name owner { name } openTasks }
    }
  """ to projects.api with variables {"name": name}, headers {"Authorization": "Bearer {viewer}"}
  expect response with
    status 200,
    data {
      "createProject": {
        "id": any id where id not in issued,
        "name": name,
        "owner": {"name": viewer},
        "openTasks": 0,
      },
    }
  afterwards owner[id] becomes viewer
  afterwards names[id] becomes name
  afterwards open[id] becomes 0
  afterwards id in issued
  afterwards id in made_projects
}

// A name of the wrong length is refused by the service, a value that is not text by Apollo.
action create_project_invalid(viewer from viewers, name from invalid project_names) {
  do graphql """
    mutation($name: String!) {
      createProject(name: $name) { id }
    }
  """ to projects.api with variables {"name": name}, headers {"Authorization": "Bearer {viewer}"}
  when name not in strings -> {
    expect response with status 400, errors [{"extensions": {"code": "BAD_USER_INPUT"}, ...}, ...]
  }
  otherwise                -> {
    expect response with
      status 200,
      data null,
      errors [{"extensions": {"code": "BAD_USER_INPUT"}, ...}]
  }
}

// Anyone's email but the viewer's own is refused, with an error at its path.
action add_task(viewer from viewers, project from project_ids, title from titles, assignee from viewers) {
  do graphql """
    mutation($project: ID!, $title: String!, $assignee: String!) {
      addTask(projectId: $project, title: $title, assignee: $assignee) {
        id
        title
        done
        assignee { name email }
        project { id openTasks }
      }
    }
  """ to projects.api with
    variables {"project": project, "title": title, "assignee": assignee},
    headers {"Authorization": "Bearer {viewer}"}
  when project not in owner or owner[project] != viewer -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["addTask"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  when assignee != viewer                               -> {
    expect response with
      status 200,
      data {
        "addTask": {
          "id": any id where id not in issued,
          "title": title,
          "done": false,
          "assignee": {"name": assignee, "email": null},
          "project": {"id": project, "openTasks": open[project] + 1},
        },
      },
      errors [{"path": ["addTask", "assignee", "email"], "extensions": {"code": "FORBIDDEN"}, ...}]
    afterwards tasks[id] becomes {
      "title": title,
      "done": false,
      "assignee": assignee,
      "project": project,
    }
    afterwards open[project] becomes open[project] + 1
    afterwards id in issued
    afterwards id in made_tasks
  }
  when viewer in emails                                 -> {
    expect response with
      status 200,
      data {
        "addTask": {
          "id": any id where id not in issued,
          "title": title,
          "done": false,
          "assignee": {"name": viewer, "email": emails[viewer]},
          "project": {"id": project, "openTasks": open[project] + 1},
        },
      }
    afterwards tasks[id] becomes {
      "title": title,
      "done": false,
      "assignee": assignee,
      "project": project,
    }
    afterwards open[project] becomes open[project] + 1
    afterwards id in issued
    afterwards id in made_tasks
  }
  otherwise                                             -> {
    expect response with
      status 200,
      data {
        "addTask": {
          "id": any id where id not in issued,
          "title": title,
          "done": false,
          "assignee": {"name": viewer, "email": null},
          "project": {"id": project, "openTasks": open[project] + 1},
        },
      }
    afterwards tasks[id] becomes {
      "title": title,
      "done": false,
      "assignee": assignee,
      "project": project,
    }
    afterwards open[project] becomes open[project] + 1
    afterwards id in issued
    afterwards id in made_tasks
  }
}

// A title of the wrong length, or an assignee that is not a user name, is refused once the project is found;
// a variable that is not text is refused by Apollo before anything else.
action add_task_invalid(viewer from viewers, project from project_ids, title from invalid titles, assignee from assignees) {
  do graphql """
    mutation($project: ID!, $title: String!, $assignee: String!) {
      addTask(projectId: $project, title: $title, assignee: $assignee) { id }
    }
  """ to projects.api with
    variables {"project": project, "title": title, "assignee": assignee},
    headers {"Authorization": "Bearer {viewer}"}
  when title not in strings or assignee not in strings  -> {
    expect response with status 400, errors [{"extensions": {"code": "BAD_USER_INPUT"}, ...}, ...]
  }
  when project not in owner or owner[project] != viewer -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["addTask"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  otherwise                                             -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["addTask"], "extensions": {"code": "BAD_USER_INPUT"}, ...}]
  }
}

action complete_task(viewer from viewers, task from task_ids) {
  do graphql """
    mutation($task: ID!) {
      completeTask(id: $task) { id title done assignee { name } project { id openTasks } }
    }
  """ to projects.api with variables {"task": task}, headers {"Authorization": "Bearer {viewer}"}
  when task not in tasks or tasks[task]["project"] not in owner -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["completeTask"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  when owner[tasks[task]["project"]] != viewer                  -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["completeTask"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  // A task already done is returned as it is.
  when tasks[task]["done"]                                      -> {
    expect response with
      status 200,
      data {
        "completeTask": {
          "id": task,
          "title": tasks[task]["title"],
          "done": true,
          "assignee": {"name": tasks[task]["assignee"]},
          "project": {"id": tasks[task]["project"], "openTasks": open[tasks[task]["project"]]},
        },
      }
  }
  otherwise                                                     -> {
    expect response with
      status 200,
      data {
        "completeTask": {
          "id": task,
          "title": tasks[task]["title"],
          "done": true,
          "assignee": {"name": tasks[task]["assignee"]},
          "project": {"id": tasks[task]["project"], "openTasks": open[tasks[task]["project"]] - 1},
        },
      }
    afterwards tasks[task]["done"] becomes true
    afterwards open[tasks[task]["project"]] becomes open[tasks[task]["project"]] - 1
  }
}

action delete_project(viewer from viewers, project from project_ids) {
  do graphql """
    mutation($project: ID!) {
      deleteProject(id: $project)
    }
  """ to projects.api with
    variables {"project": project},
    headers {"Authorization": "Bearer {viewer}"}
  when project not in owner or owner[project] != viewer -> {
    expect response with
      status 200,
      data null,
      errors [{"path": ["deleteProject"], "extensions": {"code": "NOT_FOUND"}, ...}]
  }
  otherwise                                             -> {
    expect response with status 200, data {"deleteProject": project}
    afterwards project not in owner
  }
}

action get_project(viewer from viewers, project from project_ids) {
  do graphql """
    query($project: ID!) {
      project(id: $project) { id name owner { name } openTasks }
    }
  """ to projects.api with
    variables {"project": project},
    headers {"Authorization": "Bearer {viewer}"}
  when project not in owner or owner[project] != viewer -> {
    expect response with status 200, data {"project": null}
  }
  otherwise                                             -> {
    expect response with
      status 200,
      data {
        "project": {
          "id": project,
          "name": names[project],
          "owner": {"name": viewer},
          "openTasks": open[project],
        },
      }
  }
}

// A task is visible while its project exists and belongs to the viewer.
action get_task(viewer from viewers, task from task_ids) {
  do graphql """
    query($task: ID!) {
      task(id: $task) { id title done assignee { name } project { id openTasks } }
    }
  """ to projects.api with variables {"task": task}, headers {"Authorization": "Bearer {viewer}"}
  when task not in tasks                       -> {
    expect response with status 200, data {"task": null}
  }
  when tasks[task]["project"] not in owner     -> {
    expect response with status 200, data {"task": null}
  }
  when owner[tasks[task]["project"]] != viewer -> {
    expect response with status 200, data {"task": null}
  }
  otherwise                                    -> {
    expect response with
      status 200,
      data {
        "task": {
          "id": task,
          "title": tasks[task]["title"],
          "done": tasks[task]["done"],
          "assignee": {"name": tasks[task]["assignee"]},
          "project": {"id": tasks[task]["project"], "openTasks": open[tasks[task]["project"]]},
        },
      }
  }
}

// Two projects in one operation, under two aliases: each is the viewer's, or null.
action two_projects(viewer from viewers, a from project_ids, b from project_ids) {
  do graphql """
    query($a: ID!, $b: ID!) {
      a: project(id: $a) { id name }
      b: project(id: $b) { id name }
    }
  """ to projects.api with variables {"a": a, "b": b}, headers {"Authorization": "Bearer {viewer}"}
  when (a not in owner or owner[a] != viewer) and (b not in owner or owner[b] != viewer) -> {
    expect response with status 200, data {"a": null, "b": null}
  }
  when a not in owner or owner[a] != viewer                                              -> {
    expect response with status 200, data {"a": null, "b": {"id": b, "name": names[b]}}
  }
  when b not in owner or owner[b] != viewer                                              -> {
    expect response with status 200, data {"a": {"id": a, "name": names[a]}, "b": null}
  }
  otherwise                                                                              -> {
    expect response with
      status 200,
      data {"a": {"id": a, "name": names[a]}, "b": {"id": b, "name": names[b]}}
  }
}

invariant open_tasks_are_counted {
  all(open[p] >= 0 for each p in open)
}
