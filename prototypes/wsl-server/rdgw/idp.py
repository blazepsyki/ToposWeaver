# 시험용 OIDC 서버입니다. 묻지 않고 tester로 로그인시키므로 127.0.0.1에서만 엽니다.
import base64, http.server, json, secrets, time, urllib.parse

from cryptography.hazmat.primitives import hashes
from cryptography.hazmat.primitives.asymmetric import padding, rsa

ISSUER = "http://127.0.0.1:33480"
KEY = rsa.generate_private_key(public_exponent=65537, key_size=2048)


def b64(data):
    return base64.urlsafe_b64encode(data).rstrip(b"=").decode()


def number(n):
    return b64(n.to_bytes((n.bit_length() + 7) // 8, "big"))


def id_token(client):
    now = int(time.time())
    claims = {"iss": ISSUER, "sub": "1", "aud": client, "iat": now, "exp": now + 300, "preferred_username": "tester"}
    body = ".".join(b64(json.dumps(part).encode()) for part in ({"alg": "RS256", "kid": "1"}, claims))
    return body + "." + b64(KEY.sign(body.encode(), padding.PKCS1v15(), hashes.SHA256()))


class Handler(http.server.BaseHTTPRequestHandler):
    def reply(self, value):
        body = json.dumps(value).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(body)))
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urllib.parse.urlsplit(self.path)
        if url.path == "/.well-known/openid-configuration":
            self.reply({
                "issuer": ISSUER, "authorization_endpoint": ISSUER + "/authorize", "token_endpoint": ISSUER + "/token",
                "jwks_uri": ISSUER + "/keys", "id_token_signing_alg_values_supported": ["RS256"],
                "response_types_supported": ["code"], "subject_types_supported": ["public"],
            })
        elif url.path == "/keys":
            public = KEY.public_key().public_numbers()
            self.reply({"keys": [{"kty": "RSA", "alg": "RS256", "use": "sig", "kid": "1", "n": number(public.n), "e": number(public.e)}]})
        elif url.path == "/authorize":
            query = dict(urllib.parse.parse_qsl(url.query))
            back = urllib.parse.urlencode({"code": secrets.token_hex(8), "state": query.get("state", "")})
            self.send_response(302)
            self.send_header("Location", query["redirect_uri"] + "?" + back)
            self.end_headers()
        else:
            self.send_error(404)

    def do_POST(self):
        self.rfile.read(int(self.headers.get("Content-Length", 0)))
        self.reply({"access_token": secrets.token_hex(8), "token_type": "Bearer", "expires_in": 300, "id_token": id_token("rdpgw")})


http.server.ThreadingHTTPServer(("127.0.0.1", 33480), Handler).serve_forever()
