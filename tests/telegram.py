"""Local webhook envelopes only. No Telegram API or external messaging."""
import http.client
import json
import os
import unittest
import native


class Telegram(unittest.TestCase):
    api=native.Native.api
    start=native.Native.start
    register=native.Native.register

    def setUp(self):
        native.Native.setUp(self)
        self.server.terminate()
        self.server.wait()
        self.secret=os.urandom(24).hex()
        self.env.update(IRBOARD_TELEGRAM_USERNAME="PanelExampleBot",IRBOARD_TELEGRAM_SECRET=self.secret)
        self.start()
        self.key=self.register("one")

    def deliver(self,update,text,chat=99,kind="private",secret=None,status=200):
        body={"update_id":update,"message":{"text":text,"chat":{"type":kind,"id":chat},"from":{"id":chat,"is_bot":False}}}
        c=http.client.HTTPConnection("127.0.0.1",self.port,timeout=5)
        try:
            c.request("POST","/api/v1/guest/telegram/webhook",json.dumps(body),
                {"Content-Type":"application/json","X-Telegram-Bot-Api-Secret-Token":secret or self.secret})
            r=c.getresponse()
            self.assertEqual(r.status,status)
            return json.loads(r.read())
        finally:
            c.close()

    def test_private_link_and_dedupe(self):
        link=self.api("user/telegram/link",self.key,{})["url"]
        start="/start "+link.split("=")[-1]
        self.deliver(1,start,secret="invalid",status=403)
        self.assertEqual(self.deliver(2,start,kind="group"),{"ok":True})
        self.assertIsNone(self.api("user/info",self.key)["telegram_id"])
        self.assertIn("متصل",self.deliver(3,start)["text"])
        self.assertIn("معتبر نیست",self.deliver(4,start,chat=20)["text"])
        self.assertEqual(self.api("user/info",self.key)["telegram_id"],99)
        self.assertIn("ریال",self.deliver(5,"/wallet")["text"])
        self.deliver(6,"/support test")
        self.deliver(6,"/support test")
        self.assertEqual(len(self.api("user/ticket/fetch",self.key)),1)
        self.api("user/unbindTelegram",self.key)
        self.assertNotIn("ریال",self.deliver(7,"/wallet")["text"])


if __name__=="__main__":
    unittest.main()
