"""Exercise the migration exporter without a database server: a small program stands in for the client."""
import json
import os
import stat
import sys
import tempfile
import unittest

from export_php_irboard import Database, ExportError, PhpArray, parse_env, read_panel, select, write_export


def digits(text):
    return text.encode("utf-8").hex().upper()


class ConfigurationTest(unittest.TestCase):
    def test_env_values_are_read_as_laravel_reads_them(self):
        env = parse_env(
            "# comment\nAPP_KEY=base64:AbC+/=\nexport APP_NAME=\"My \\\"Panel\\\" #1\"\n"
            "DB_PASSWORD='p#a\"ss $word'\nMAIL_HOST=smtp.example.org # the relay\nMAIL_USERNAME=null\nEMPTY=\n"
        )
        self.assertEqual(
            env,
            {
                "APP_KEY": "base64:AbC+/=",
                "APP_NAME": 'My "Panel" #1',
                "DB_PASSWORD": 'p#a"ss $word',
                "MAIL_HOST": "smtp.example.org",
                "MAIL_USERNAME": "",
                "EMPTY": "",
            },
        )

    def test_settings_are_read_as_php_writes_them(self):
        settings = PhpArray(
            "<?php\n return array (\n  'app_name' => 'It\\'s \\\\ fine',\n  'invite_commission' => 10,\n"
            "  'rate' => -1.5,\n  'force' => true,\n  'logo' => NULL,\n  'nul' => 'a' . \"\\0\" . 'b',\n"
            "  'deposit_bounus' => \n  array (\n    0 => '100:10',\n    1 => '200:25',\n  ),\n"
            "  'gaps' => \n  array (\n    1 => 'one',\n    3 => 'three',\n  ),\n  'none' => \n  array (\n  ),\n) ;"
        ).read()
        self.assertEqual(
            dict(settings),
            {
                "app_name": "It's \\ fine",
                "invite_commission": 10,
                "rate": -1.5,
                "force": True,
                "logo": None,
                "nul": "a\0b",
                "deposit_bounus": ["100:10", "200:25"],
                "gaps": {"1": "one", "3": "three"},
                "none": [],
            },
        )

    def test_settings_nobody_can_read_stop_the_export(self):
        with tempfile.TemporaryDirectory() as root:
            os.makedirs(os.path.join(root, "config"))
            with open(os.path.join(root, "config", "v2board.php"), "w") as file:
                file.write("<?php return array('app_name' => env('NAME'));")
            with self.assertRaises(ExportError):
                read_panel(root, {}, "/does/not/exist")

    def test_what_the_panel_keeps_in_files(self):
        with tempfile.TemporaryDirectory() as root:
            for name, text in {
                "config/v2board.php": "<?php\n return array (\n  'app_name' => 'پنل',\n) ;",
                "config/theme/default.php": "<?php\n return array (\n  'theme_color' => 'black',\n) ;",
                "resources/rules/custom.clash.yaml": "port: 7890\n",
                "resources/rules/default.clash.yaml": "port: 1\n",
                "storage/appstore/apps.json": '{"categories": []}',
                "storage/app/music-streams.json": '{"ab": "https://example.org/a.mp3"}',
            }.items():
                os.makedirs(os.path.dirname(os.path.join(root, name)), exist_ok=True)
                with open(os.path.join(root, name), "w", encoding="utf-8") as file:
                    file.write(text)
            panel = read_panel(root, {"APP_KEY": "base64:x", "DB_PASSWORD": "secret"}, None)
        self.assertEqual(panel["env"], {"APP_KEY": "base64:x"})
        self.assertEqual(panel["config"], {"app_name": "پنل"})
        self.assertEqual(panel["themes"], {"default": {"theme_color": "black"}})
        self.assertEqual(panel["rules"], {"custom.clash.yaml": "port: 7890\n"})
        self.assertEqual(panel["store"], {"categories": []})
        self.assertEqual(panel["streams"], {"ab": "https://example.org/a.mp3"})


class DatabaseTest(unittest.TestCase):
    SCHEMA = [
        ("migrations", "id", "int"),
        ("v2_log", "id", "int"),
        ("v2_plan", "id", "int"),
        ("v2_plan", "custom_key", "varchar"),
        ("v2_user", "id", "int"),
        ("v2_user", "email", "varchar"),
        ("v2_user", "expired_at", "bigint"),
        ("v2_user", "rate", "decimal"),
    ]

    def setUp(self):
        self.folder = tempfile.TemporaryDirectory()
        self.addCleanup(self.folder.cleanup)

    def database(self, answers, schema=SCHEMA, code=0):
        """A client that prints [answers] to the second question, whatever it is asked."""
        binary = os.path.join(self.folder.name, "mysql")
        described = "\n".join("\t".join([digits(table), digits(column), kind]) for table, column, kind in schema)
        with open(binary, "w", encoding="utf-8") as file:
            file.write(
                "#!%s\nimport sys\nasked = sys.stdin.read()\n"
                "print(%r if 'information_schema' in asked else %r)\n"
                "sys.exit(0 if 'information_schema' in asked else %d)\n"
                % (sys.executable, described, "\n".join(answers), code)
            )
        os.chmod(binary, 0o700)
        return Database(binary, "panel", "localhost", 3306, "root", "", None)

    def export(self, database, **options):
        path = os.path.join(self.folder.name, "export.jsonl")
        write_export(path, {"config": {}}, database, **options)
        self.assertEqual(stat.S_IMODE(os.stat(path).st_mode), 0o600)
        with open(path, encoding="utf-8") as file:
            return [json.loads(line) for line in file]

    def test_rows_keep_their_types_and_null_is_not_a_word(self):
        text = "NULL\tnext\nline \\N «پنل» 😀"
        lines = self.export(
            self.database(
                [
                    "#\t0",
                    "1\tN",
                    "2\t" + digits("NULL"),
                    "#\t1",
                    "7\t%s\tN\t1.50" % digits(text),
                    "8\t\t0\tN",
                ]
            ),
            logs=False,
        )
        self.assertEqual(lines[0]["irboard"], "php-export")
        self.assertEqual(lines[0]["version"], 3)
        self.assertEqual(lines[0]["left_out"], ["migrations", "v2_log"])
        self.assertEqual(
            lines[1:-1],
            [
                {"table": "v2_plan", "row": {"id": 1, "custom_key": None}},
                {"table": "v2_plan", "row": {"id": 2, "custom_key": "NULL"}},
                {"table": "v2_user", "row": {"id": 7, "email": text, "expired_at": None, "rate": "1.50"}},
                {"table": "v2_user", "row": {"id": 8, "email": "", "expired_at": 0, "rate": None}},
            ],
        )
        self.assertEqual(lines[-1], {"end": {"v2_plan": 2, "v2_user": 2}})

    def test_an_export_that_breaks_off_leaves_no_file(self):
        for database in (self.database(["#\t0", "1\tN"], code=1), self.database(["#\t0", "1\tNULL"])):
            with self.assertRaises(ExportError):
                self.export(database)
            self.assertEqual(os.listdir(self.folder.name), ["mysql"])

    def test_another_database_is_refused(self):
        with self.assertRaises(ExportError):
            self.export(self.database([], schema=[("posts", "id", "int")]))

    def test_texts_are_asked_for_as_digits(self):
        self.assertEqual(
            select("v2_user", [("id", "int"), ("odd`name", "text")]),
            "SELECT IF(`id` IS NULL, 'N', `id`), IF(`odd``name` IS NULL, 'N', HEX(CONVERT(`odd``name` USING utf8mb4)))"
            " FROM `v2_user` ORDER BY `id`;",
        )


if __name__ == "__main__":
    unittest.main()
