"""Exercise the migration exporter without a live MySQL server."""
import unittest
from unittest.mock import Mock

from export_php_irboard import export_database, parse_mysql_tsv


class ExportTest(unittest.TestCase):
    def export_users(self, rows):
        runner = Mock()
        runner.tables.return_value = {"v2_user"}
        runner.query.return_value = rows
        return export_database(runner, None)["users"]

    def test_only_sql_null_means_permanent(self):
        rows = parse_mysql_tsv(
            "email\texpired_at\n"
            "a@example.org\tNULL\nb@example.org\t\\N\n"
            "c@example.org\t0\nd@example.org\t1720000000\n"
        )
        rows.append({"email": "e@example.org"})
        users = self.export_users(rows)
        self.assertEqual([u["expired_at"] for u in users], [None, None, 0, 1720000000, 0])

    def test_invalid_expiry_cannot_grant_permanent_access(self):
        with self.assertRaises(ValueError):
            self.export_users([{"email": "test@example.org", "expired_at": "invalid"}])

    def test_subscription_fields(self):
        rows = parse_mysql_tsv(
            "email\tgroup_id\tdevice_limit\tbalance\tauto_renewal\tremind_expire\n"
            "test@example.org\t92\t4\t-90\t1\t0\n"
        )
        user, = self.export_users(rows)
        self.assertEqual(user["group_id"], 92)
        self.assertEqual(user["device_limit"], 4)
        self.assertEqual(user["balance"], -90)
        self.assertTrue(user["auto_renewal"])
        self.assertFalse(user["remind_expire"])


if __name__ == "__main__":
    unittest.main()
