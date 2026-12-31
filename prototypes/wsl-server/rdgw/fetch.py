# rdpgw의 공식 컨테이너 이미지에서 실행에 필요한 파일만 꺼냅니다. 실행 파일을 따로 배포하지 않기 때문입니다.
# 실행: python3 -I fetch.py <저장할 폴더>
import hashlib, io, json, os, sys, tarfile, urllib.request

REPO = "https://ghcr.io/v2/bolkedebruin/rdpgw"
# v3.2.1, linux/amd64입니다. 내용은 이 해시로 확인합니다.
MANIFEST = "sha256:d62a387aeb534a4d457b6172a1e8eee3968dd9ecc37b70c679199b9eeca2b1f9"
WANTED = {"opt/rdpgw/rdpgw", "opt/rdpgw/rdpgw-auth", "lib/ld-musl-x86_64.so.1", "usr/lib/libpam.so.0.85.1"}


class DropLogin(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, *args):
        request = super().redirect_request(*args)
        request.headers.pop("Authorization", None)
        return request


opener = urllib.request.build_opener(DropLogin)


def get(url, digest=None, **headers):
    data = opener.open(urllib.request.Request(url, headers=headers), timeout=120).read()
    if digest and "sha256:" + hashlib.sha256(data).hexdigest() != digest:
        raise SystemExit(f"내용이 다릅니다: {url}")
    return data


token = json.loads(get("https://ghcr.io/token?scope=repository:bolkedebruin/rdpgw:pull&service=ghcr.io"))["token"]
login = {"Authorization": "Bearer " + token}
accept = "application/vnd.oci.image.manifest.v1+json, application/vnd.docker.distribution.manifest.v2+json"
manifest = json.loads(get(f"{REPO}/manifests/{MANIFEST}", MANIFEST, Accept=accept, **login))
os.makedirs(sys.argv[1], exist_ok=True)
found = set()
for layer in manifest["layers"]:
    data = get(f"{REPO}/blobs/{layer['digest']}", layer["digest"], **login)
    with tarfile.open(fileobj=io.BytesIO(data)) as tar:
        for member in tar:
            if member.isfile() and member.name in WANTED:
                found.add(member.name)
                with open(os.path.join(sys.argv[1], os.path.basename(member.name)), "wb") as out:
                    out.write(tar.extractfile(member).read())
if found != WANTED:
    raise SystemExit(f"이미지에 없는 파일: {WANTED - found}")
