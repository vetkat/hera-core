from tools import e2e


def test_a_frame_is_the_length_in_digits_and_then_the_json_text():
    assert e2e.encode_frame({"do": "x"}) == b'10{"do":"x"}'


def test_the_length_of_a_frame_counts_bytes_and_not_characters():
    frame = e2e.encode_frame({"k": "é"})
    assert frame == '10{"k":"é"}'.encode()


def test_decode_gives_the_object_and_the_rest():
    data = e2e.encode_frame({"a": 1}) + b"7{"
    assert e2e.decode_frame(data) == ({"a": 1}, b"7{")


def test_decode_gives_nothing_for_a_frame_that_is_not_complete():
    frame = e2e.encode_frame({"a": 1})
    for end in range(len(frame)):
        assert e2e.decode_frame(frame[:end]) is None, end


def test_decode_skips_line_ends_between_frames():
    assert e2e.decode_frame(b"\r\n" + e2e.encode_frame({"a": 1})) == ({"a": 1}, b"")


def test_the_registration_mac_is_the_one_of_the_synapse_documents():
    # HMAC-SHA1 over nonce, user, password and the admin word, with a zero byte between them.
    mac = e2e.registration_mac("secret", "nonce", "user", "password", admin=False)
    # The value is from the command line tool openssl.
    assert mac == "c1f0d90d291fd4e72d1a2b0f7115902c4a0348eb"
    assert mac == e2e.registration_mac("secret", "nonce", "user", "password", admin=False)
    assert mac != e2e.registration_mac("secret", "nonce", "user", "password", admin=True)
    assert mac != e2e.registration_mac("other", "nonce", "user", "password", admin=False)
    assert mac != e2e.registration_mac("secret", "nonce", "user", "passwor", admin=False)


def _reply(sender="@hera:hs.test", body="pong", target="$ping", kind="m.room.message"):
    return {
        "type": kind,
        "sender": sender,
        "content": {
            "msgtype": "m.text",
            "body": body,
            "m.relates_to": {"m.in_reply_to": {"event_id": target}},
        },
    }


def test_a_reply_of_the_bot_with_the_body_to_the_target_is_the_wanted_reply():
    assert e2e.is_reply(_reply(), "@hera:hs.test", "pong", "$ping")


def test_each_difference_makes_it_another_event():
    bot = "@hera:hs.test"
    assert not e2e.is_reply(_reply(sender="@u:hs.test"), bot, "pong", "$ping")
    assert not e2e.is_reply(_reply(body="ping"), bot, "pong", "$ping")
    assert not e2e.is_reply(_reply(target="$other"), bot, "pong", "$ping")
    assert not e2e.is_reply(_reply(kind="m.room.member"), bot, "pong", "$ping")


def test_a_message_that_is_no_reply_is_not_the_wanted_reply():
    event = _reply()
    del event["content"]["m.relates_to"]
    assert not e2e.is_reply(event, "@hera:hs.test", "pong", "$ping")
    assert not e2e.is_reply({"type": "m.room.message"}, "@hera:hs.test", "pong", "$ping")


def test_the_shared_secret_comes_from_the_generated_configuration():
    text = 'server_name: "hs.test"\nregistration_shared_secret: "a:b,c"\nother: 1\n'
    assert e2e.shared_secret(text) == "a:b,c"
    assert e2e.shared_secret("registration_shared_secret: plain\n") == "plain"
    assert e2e.shared_secret("server_name: x\n") is None
