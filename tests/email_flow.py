"""Tests use a private local file sink. No email leaves this machine."""
import json
import re
import unittest
import native


class Mail(unittest.TestCase):
    api = native.Native.api
    start = native.Native.start

    def setUp(self):
        native.Native.setUp(self)
        self.server.terminate()
        self.server.wait()
        self.mail = self.path/"message"
        sink = self.path/"capture"
        sink.write_text('#!/bin/sh\ncat > "$CAPTURE"\n')
        sink.chmod(0o700)
        settings = self.path/"guest.json"
        settings.write_text(json.dumps({"email_verify":1,"email_whitelist_enable":1,"email_whitelist_suffix":["example.org"]}))
        self.env.update(IRBOARD_SENDMAIL=str(sink),CAPTURE=str(self.mail),IRBOARD_GUEST=str(settings))
        self.start()

    def code(self):
        return re.search(r"^([0-9]{6})$",self.mail.read_text(),re.M).group(1)

    def test_reset_and_replay(self):
        credentials=dict(email="address@example.org",password="test-password")
        send="passport/comm/sendEmailVerify"
        register="passport/auth/register"
        reset="passport/auth/forget"
        self.api(register,post=credentials,status=422)
        self.api(send,post=dict(email=credentials["email"],isforget=0),form=True)
        code=self.code()
        self.api(send,post=dict(email=credentials["email"]),status=429)
        key=self.api(register,post=dict(credentials,email_code=code))["auth_data"]
        self.api(reset,post=dict(credentials,email_code=code),status=422)
        self.api(send,post=dict(email=credentials["email"],isforget=1))
        new=dict(credentials,email_code=self.code(),password="new-password")
        self.api(reset,post=new)
        self.api(reset,post=new,status=422)
        self.api("user/info",key,status=403)
        self.api("passport/auth/login",post=credentials,status=403)
        self.api("passport/auth/login",post=new)

    def test_limits(self):
        send="passport/comm/sendEmailVerify"
        for invalid in ["a@example.com","a@example.org\nBcc:other@example.org","-a@example.org"]:
            self.api(send,post=dict(email=invalid),status=422)
        self.assertFalse(self.mail.exists())
        credentials=dict(email="address@example.org",password="test-password")
        self.api(send,post=dict(email=credentials["email"]))
        right=self.code()
        wrong="000001" if right!="000001" else "000002"
        for code in [wrong]*3+[right]:
            self.api("passport/auth/register",post=dict(credentials,email_code=code),status=422)


if __name__=="__main__":
    unittest.main()
