"""Export the public Pinch64 issue fields used for work selection."""

import datetime
import json
import subprocess

QUERY = """
query($endCursor: String) {
  user(login: "boburning") {
    projectV2(number: 3) {
      public
      field(name: "Status") { __typename }
      items(first: 100, after: $endCursor) {
        totalCount
        pageInfo { hasNextPage endCursor }
        nodes {
          isArchived
          content {
            ... on Issue {
              number
              repository { nameWithOwner isPrivate }
            }
          }
          status: fieldValueByName(name: "Status") {
            ... on ProjectV2ItemFieldSingleSelectValue { name }
          }
          priority: fieldValueByName(name: "Priority") {
            ... on ProjectV2ItemFieldSingleSelectValue { name }
          }
          size: fieldValueByName(name: "Size") {
            ... on ProjectV2ItemFieldSingleSelectValue { name }
          }
        }
      }
    }
  }
}
"""


def read_page(cursor):
    args = ["gh", "api", "graphql", "-f", "query=" + QUERY]
    if cursor:
        args.extend(["-f", "endCursor=" + cursor])
    response = json.loads(subprocess.check_output(args))
    if response.get("errors"):
        raise ValueError("Incomplete Project response")
    return response["data"]["user"]["projectV2"]


def snapshot(fetch=read_page):
    started = datetime.datetime.now(datetime.timezone.utc).isoformat()
    cursor = total = None
    seen = 0
    issues = {}
    while True:
        project = fetch(cursor)
        if project["public"] is not True:
            raise ValueError("Refusing to export a private project")
        if project["field"]["__typename"] != "ProjectV2SingleSelectField":
            raise ValueError("Missing single-select Status")
        page = project["items"]
        if total is None:
            total = page["totalCount"]
        if page["totalCount"] != total:
            raise ValueError("Project changed during export")
        for card in page["nodes"]:
            seen += 1
            issue = card["content"]
            if card["isArchived"] or not issue or "number" not in issue:
                continue
            repo = issue["repository"]
            if repo["nameWithOwner"] != "boburning/pinch64" or repo["isPrivate"] is not False:
                continue
            number = issue["number"]
            if number in issues:
                raise ValueError("Duplicate issue across Project pages")
            issues[number] = {
                key: (card[key] or {}).get("name")
                for key in ("status", "priority", "size")
            }
        info = page["pageInfo"]
        if not info["hasNextPage"]:
            break
        cursor = info["endCursor"]
        if not cursor or not page["nodes"] or seen >= total:
            raise ValueError("Invalid Project pagination")
    if seen != total or not issues:
        raise ValueError("Incomplete or empty Project snapshot")
    return {
        "schema": 1,
        "project": "https://github.com/users/boburning/projects/3",
        "read_started_at": started,
        "issues": dict(sorted(issues.items())),
    }


if __name__ == "__main__":
    print(json.dumps(snapshot(), indent=2))
