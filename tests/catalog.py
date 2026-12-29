import http.client
import json
import unittest
import admin


class Catalog(unittest.TestCase):
    setUp = admin.Admin.setUp
    start = admin.Admin.start
    api = admin.Admin.api
    rotate = admin.Admin.rotate
    register = admin.Admin.register

    def mobile(self):
        c=http.client.HTTPConnection("127.0.0.1",self.port,timeout=5)
        try:
            c.request("GET","/api/v1/guest/comm/appConfig")
            r=c.getresponse()
            self.assertEqual(r.status,200)
            return json.loads(r.read()).get("store",{})
        finally:
            c.close()

    def test_publication(self):
        key=self.register("member")
        app=dict(name="Test",category="android",downloadUrl="https://example.org/a.apk")
        self.api("admin/appstore/save-app",key,app,403)
        self.api("admin/appstore/save-app",self.admin,dict(app,downloadUrl="http://example.org/"),422)
        created=self.api("admin/appstore/save-app",self.admin,app)
        banner=self.api("admin/appstore/save-banner",self.admin,dict(title="Banner",image="https://example.org/a.png"))
        self.assertEqual(self.mobile()["apps"][0]["platforms"],["android"])
        self.assertEqual(self.mobile()["banners"][0]["title"],"Banner")
        self.api("admin/appstore/save-app",self.admin,dict(app,**created,version="2"))
        web=self.api("user/appstore/list",key)
        self.assertEqual(web["categories"][0]["apps"][0]["version"],"2")
        self.api("admin/appstore/delete-banner",self.admin,banner)
        self.api("admin/appstore/delete-app",self.admin,created)
        self.assertEqual(self.mobile(),{})


if __name__=="__main__":
    unittest.main()
