"""Private, per-user discovery and client credentials for local automation."""

from __future__ import annotations

import json
import os
import re
import stat
from pathlib import Path
from uuid import uuid4

import config

CLIENT_ID = re.compile(r"^[a-f0-9]{32}$")
ENDPOINT = re.compile(r"^http://127\.0\.0\.1:([0-9]{1,5})/api/v1/automation$")


def private_root():
    root = config.get_user_data_dir() / "automation"
    root.mkdir(mode=0o700, parents=True, exist_ok=True)
    secure(root)
    return root


def secure(path):
    if path.is_symlink():
        raise PermissionError("Automation registration cannot be a symbolic link")
    if os.name != "nt":
        path.chmod(0o700 if path.is_dir() else 0o600)
        return
    import ntsecuritycon
    import win32api
    import win32con
    import win32security

    token = win32security.OpenProcessToken(win32api.GetCurrentProcess(), win32con.TOKEN_QUERY)
    try:
        sid = win32security.GetTokenInformation(token, win32security.TokenUser)[0]
    finally:
        token.Close()
    acl = win32security.ACL()
    flags = win32con.OBJECT_INHERIT_ACE | win32con.CONTAINER_INHERIT_ACE if path.is_dir() else 0
    acl.AddAccessAllowedAceEx(win32security.ACL_REVISION, flags, ntsecuritycon.FILE_ALL_ACCESS, sid)
    descriptor = win32security.SECURITY_DESCRIPTOR()
    descriptor.SetSecurityDescriptorDacl(1, acl, 0)
    win32security.SetFileSecurity(str(path), win32security.DACL_SECURITY_INFORMATION |
                                 win32security.PROTECTED_DACL_SECURITY_INFORMATION, descriptor)


def write_private(path, data):
    path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    secure(path.parent)
    temporary = path.with_name(f".{path.name}.{uuid4().hex}.tmp")
    try:
        with temporary.open("x", encoding="utf-8") as handle:
            secure(temporary)
            json.dump(data, handle, ensure_ascii=False)
            handle.flush()
            os.fsync(handle.fileno())
        os.replace(temporary, path)
    finally:
        temporary.unlink(missing_ok=True)


def read_private(path):
    metadata = path.lstat()
    if not stat.S_ISREG(metadata.st_mode) or metadata.st_size > 65536:
        raise ValueError("Invalid automation registration")
    if os.name != "nt" and (metadata.st_uid != os.getuid() or metadata.st_mode & 0o077):
        raise PermissionError("Automation registration must be private to the current user")
    if os.name == "nt":
        import win32api
        import win32con
        import win32security
        token = win32security.OpenProcessToken(win32api.GetCurrentProcess(), win32con.TOKEN_QUERY)
        try:
            sid = win32security.GetTokenInformation(token, win32security.TokenUser)[0]
        finally:
            token.Close()
        acl = win32security.GetFileSecurity(str(path), win32security.DACL_SECURITY_INFORMATION).GetSecurityDescriptorDacl()
        if acl is None or any(acl.GetAce(i)[0][0] == win32security.ACCESS_ALLOWED_ACE_TYPE
                              and acl.GetAce(i)[2] != sid for i in range(acl.GetAceCount())):
            raise PermissionError("Automation registration must be private to the current user")
    return json.loads(path.read_text(encoding="utf-8"))


def credential_path(client_id):
    if not CLIENT_ID.fullmatch(client_id):
        raise ValueError("Invalid client ID")
    return private_root() / "clients" / f"{client_id}.json"


def publish_instance(port, instance_id, connection_secret):
    write_private(private_root() / "instance.json", {
        "version": 1, "instance_id": instance_id, "pid": os.getpid(),
        "connection_secret": connection_secret,
        "endpoint": f"http://127.0.0.1:{port}/api/v1/automation",
    })


def discover(client_id):
    instance = read_private(private_root() / "instance.json")
    credentials = read_private(credential_path(client_id))
    endpoint = instance.get("endpoint", "")
    match = ENDPOINT.fullmatch(endpoint)
    if (instance.get("version") != 1 or not match or not 0 < int(match[1]) < 65536
            or not CLIENT_ID.fullmatch(str(instance.get("instance_id", "")))
            or not re.fullmatch(r"[a-f0-9]{64}", instance.get("connection_secret", ""))
            or credentials.get("client_id") != client_id
            or not re.fullmatch(r"[a-f0-9]{64}", credentials.get("token", ""))):
        raise ValueError("Invalid automation registration")
    return endpoint, credentials["token"], instance["instance_id"], instance["connection_secret"]
