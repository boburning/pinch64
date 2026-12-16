import json
import unittest
from unittest.mock import Mock, patch

import project_snapshot as exporter


def card(number, repo="boburning/pinch64", private=False, archived=False):
    return {
        "content": {"number": number, "repository": {"nameWithOwner": repo, "isPrivate": private}},
        "isArchived": archived,
        "status": {"name": "Review"},
        "priority": {"name": "P1"},
        "size": None,
        "notes": "unpublished",
    }


def page(cards, total=None, cursor=None):
    return {
        "public": True,
        "field": {"__typename": "ProjectV2SingleSelectField"},
        "items": {
            "totalCount": len(cards) if total is None else total,
            "nodes": cards,
            "pageInfo": {"hasNextPage": bool(cursor), "endCursor": cursor},
        },
    }


class SnapshotTests(unittest.TestCase):
    def test_pages_and_public_fields(self):
        excluded = [card(3, archived=True), card(4, private=True), card(5, repo="other/repo"),
                    dict(card(6), content=None), dict(card(7), content={})]
        fetch = Mock(side_effect=[page([card(8)] + excluded, 7, "next"),
                                  page([dict(card(1), status=None)], 7)])
        result = json.loads(json.dumps(exporter.snapshot(fetch)))
        self.assertEqual([c.args for c in fetch.call_args_list], [(None,), ("next",)])
        self.assertEqual(list(result["issues"]), ["1", "8"])
        self.assertEqual(result["issues"]["8"], {"status": "Review", "priority": "P1", "size": None})
        self.assertIsNone(result["issues"]["1"]["status"])
        self.assertIn("+00:00", result["read_started_at"])

    def test_refuse_invalid_exports(self):
        for pages in [
            [dict(page([card(1)]), public=False)],
            [page([])], [page([card(1)], 2)],
            [page([card(1)], 2, "next"), page([card(1)], 2)],
            [page([card(1)], 2, "next"), page([card(2)], 3)],
            [page([card(1)], 1, "next")],
        ]:
            with self.subTest(pages=pages), self.assertRaises(ValueError):
                exporter.snapshot(Mock(side_effect=pages))

    @patch("project_snapshot.subprocess.check_output")
    def test_partial_graphql_failure(self, gh):
        gh.return_value = b'{"errors":[{}],"data":{}}'
        with self.assertRaises(ValueError):
            exporter.read_page("cursor")
        self.assertIn("endCursor=cursor", gh.call_args.args[0])
