"""Contract boundary tests with deterministic GenLayer responses."""

import hashlib
import importlib.util
import json
import pathlib
import sys
import types
import unittest
from collections import deque
from unittest.mock import patch


class Return:
    def __init__(self, calldata):
        self.calldata = calldata


def digest(value):
    return "0x" + hashlib.sha256(value.encode("utf-8")).hexdigest()


class MandateTests(unittest.TestCase):
    def setUp(self):
        self.answers = deque()
        self.prompts = []

        def prompt(value, **kwargs):
            self.prompts.append(value)
            return self.answers.popleft()

        def consensus(leader, validator):
            result = leader()
            if not validator(Return(result)):
                raise RuntimeError("Independent validators disagreed")
            return result

        sdk = types.ModuleType("genlayer")
        sdk.gl = types.SimpleNamespace(
            Contract=object,
            message=types.SimpleNamespace(sender_address="operator"),
            public=types.SimpleNamespace(view=lambda method: method, write=lambda method: method),
            nondet=types.SimpleNamespace(exec_prompt=prompt),
            vm=types.SimpleNamespace(Return=Return, run_nondet_unsafe=consensus),
            UserError=ValueError,
        )
        sdk.TreeMap = dict
        sdk.Address = str
        sdk.u256 = int
        sdk.__all__ = ["gl", "TreeMap", "Address", "u256"]
        path = pathlib.Path(__file__).resolve().parents[1] / "AgentMandate.py"
        spec = importlib.util.spec_from_file_location("mandate", path)
        module = importlib.util.module_from_spec(spec)
        with patch.dict(sys.modules, {"genlayer": sdk}):
            spec.loader.exec_module(module)
        self.sdk = sdk
        self.contract = module.AgentMandate()
        self.contract.policies = {}
        self.contract.versions = {}
        self.contract.decisions = {}
        self.mandate = "Only research APIs with dataset evidence. Café data qualifies."
        self.mandate_hash = digest(self.mandate)
        self.request_id = "0x" + "b" * 64
        self.contract.register_policy("vault", "vault", 1, self.mandate_hash, self.mandate)
        self.policy_key = "vault:vault:1"
        self.request = {
            "network": "stellar:testnet",
            "treasury_id": "vault",
            "agent_id": "vault",
            "policy_version": 1,
            "mandate_hash": self.mandate_hash,
            "asset": "usdc-sac",
            "amount_units": "25000000",
            "recipient": "research-vendor",
            "expires_at": 1795900000,
            "service": "Dataset API",
            "purpose": "Research a market",
            "evidence": "Invoice for café data",
        }

    def evaluate(self, description=None, request_hash=None):
        payload = description if description is not None else json.dumps(self.request, ensure_ascii=False)
        self.contract.evaluate(self.request_id, self.policy_key, request_hash or digest(payload), payload)

    def add_verdict(self, status="approved"):
        verdict = {"status": status, "reason": "The dataset API matches the research mandate."}
        self.answers.extend([verdict, verdict, {"grounded": True}])

    def test_exact_text_is_required_for_policy_registration(self):
        with self.assertRaisesRegex(ValueError, "Mandate hash does not match"):
            self.contract.register_policy("vault", "vault", 2, self.mandate_hash, self.mandate + " ")
        self.assertEqual(self.contract.get_policy("vault:vault:2"), "")

    def test_policy_registration_checks_vault_binding_hash_and_text(self):
        for agent, text, mandate_hash, error in [
            ("elsewhere", self.mandate, self.mandate_hash, "same vault"),
            ("vault", self.mandate, "abcd", "Expected a bytes32 reference"),
            ("vault", self.mandate, "0x" + "g" * 64, "Invalid bytes32 reference"),
            ("vault", "  short  ", digest("  short  "), "8 to 4000 characters"),
            ("vault", "a" * 4001, digest("a" * 4001), "8 to 4000 characters"),
        ]:
            with self.subTest(agent=agent, error=error), self.assertRaisesRegex(ValueError, error):
                self.contract.register_policy("vault", agent, 2, mandate_hash, text)
        self.assertEqual(self.contract.get_policy("vault:vault:2"), "")

    def test_exact_utf8_request_and_immutable_policy_are_bound_to_decision(self):
        self.add_verdict()
        payload = json.dumps(self.request, ensure_ascii=False, separators=(",", ":"))
        self.evaluate(payload)
        decision = json.loads(self.contract.get_decision(self.request_id))
        self.assertEqual(
            decision,
            {
                "request_id": self.request_id,
                "status": "approved",
                "reason": "The dataset API matches the research mandate.",
                "request_hash": digest(payload),
                "mandate_hash": self.mandate_hash,
                "policy_key": "vault:vault:1",
                "policy_version": 1,
            },
        )
        self.assertEqual(len(self.prompts), 3)
        self.assertEqual(self.prompts[0], self.prompts[1])
        self.assertTrue(self.prompts[0].endswith(payload))
        with self.assertRaisesRegex(ValueError, "already evaluated"):
            self.evaluate(payload)

    def test_reserialized_request_fails_without_calling_validators(self):
        payload = json.dumps(self.request, ensure_ascii=False)
        with self.assertRaisesRegex(ValueError, "Request hash does not match"):
            self.evaluate(payload + "\n", digest(payload))
        self.assertEqual(self.prompts, [])
        self.assertEqual(self.contract.get_decision(self.request_id), "")

    def test_correctly_hashed_request_cannot_borrow_another_policy_or_network(self):
        changes = {
            "network": "stellar:mainnet",
            "treasury_id": "different-vault",
            "agent_id": "different-vault",
            "mandate_hash": "0x" + "8" * 64,
            "policy_version": 2,
        }
        for field, value in changes.items():
            with self.subTest(field=field), self.assertRaisesRegex(ValueError, "does not match"):
                request = {**self.request, field: value}
                self.evaluate(json.dumps(request, ensure_ascii=False))
        self.assertEqual(self.prompts, [])

    def test_invalid_request_fields_never_reach_validators(self):
        for field, value in [
            ("amount_units", "9223372036854775808"),
            ("amount_units", "01"),
            ("amount_units", 100),
            ("amount_units", "0"),
            ("asset", ""),
            ("recipient", []),
            ("expires_at", True),
            ("purpose", ""),
            ("evidence", {}),
        ]:
            with self.subTest(field=field, value=value), self.assertRaises(ValueError):
                self.evaluate(json.dumps({**self.request, field: value}))
        for payload in [
            json.dumps({**self.request, "unreviewed": "extra"}),
            json.dumps(self.request)[:-1] + ', "amount_units": "1"}',
        ]:
            with self.subTest(payload=payload), self.assertRaises(ValueError):
                self.evaluate(payload)
        oversized = {**self.request, "evidence": "é" * 6000}
        with self.assertRaisesRegex(ValueError, "exceeds 12000 bytes"):
            self.evaluate(json.dumps(oversized, ensure_ascii=False))
        self.assertEqual(self.prompts, [])

    def test_unknown_policy_never_reaches_validators(self):
        payload = json.dumps(self.request)
        with self.assertRaisesRegex(ValueError, "Unknown policy"):
            self.contract.evaluate(self.request_id, "vault:vault:2", digest(payload), payload)
        self.assertEqual(self.prompts, [])

    def test_validators_disagreeing_on_status_cannot_approve(self):
        self.answers.extend([
            {"status": "approved", "reason": "The service provides a dataset."},
            {"status": "rejected", "reason": "Dataset access is unsubstantiated."},
        ])
        with self.assertRaisesRegex(RuntimeError, "Independent validators disagreed"):
            self.evaluate()
        self.assertEqual(self.contract.get_decision(self.request_id), "")

    def test_malformed_independent_verdict_counts_as_disagreement(self):
        self.answers.extend([
            {"status": "approved", "reason": "The service provides a dataset."},
            {"status": "approved", "reason": {}},
        ])
        with self.assertRaisesRegex(RuntimeError, "Independent validators disagreed"):
            self.evaluate()
        self.assertEqual(len(self.prompts), 2)
        self.assertEqual(self.contract.get_decision(self.request_id), "")

    def test_no_verdict_when_the_consensus_leader_fails(self):
        def failed_leader(_, validator):
            self.assertFalse(validator(object()))
            raise RuntimeError("Independent validators disagreed")

        with patch.object(self.sdk.gl.vm, "run_nondet_unsafe", failed_leader):
            with self.assertRaisesRegex(RuntimeError, "Independent validators disagreed"):
                self.evaluate()
        self.assertEqual(self.prompts, [])
        self.assertEqual(self.contract.get_decision(self.request_id), "")

    def test_validators_can_reject_an_ungrounded_explanation(self):
        self.answers.extend([
            {"status": "approved", "reason": "The invoice proves every service was already rendered."},
            {"status": "approved", "reason": "The invoice describes a dataset service."},
            {"grounded": False},
        ])
        with self.assertRaisesRegex(RuntimeError, "Independent validators disagreed"):
            self.evaluate()
        self.assertEqual(len(self.prompts), 3)
        self.assertEqual(self.contract.get_decision(self.request_id), "")

    def test_incomplete_evidence_is_preserved_as_needs_information(self):
        self.add_verdict("needs_information")
        self.evaluate(json.dumps({**self.request, "evidence": ""}))
        decision = json.loads(self.contract.get_decision(self.request_id))
        self.assertEqual(decision["status"], "needs_information")

    def test_malformed_verdict_never_creates_a_decision(self):
        for result, error in [
            (None, "Expected a structured verdict"),
            ({"status": "pending", "reason": "Waiting for a response"}, "Invalid verdict status"),
            ({"status": "approved", "reason": {}}, "Verdict requires"),
        ]:
            with self.subTest(result=result), self.assertRaisesRegex(ValueError, error):
                self.answers.append(result)
                self.evaluate()
        self.assertEqual(self.contract.get_decision(self.request_id), "")

    def test_only_operator_writes_and_versions_remain_readable(self):
        self.sdk.gl.message.sender_address = "another-user"
        revised = "Only approved research data."
        with self.assertRaisesRegex(ValueError, "Only the governance operator"):
            self.contract.register_policy("vault", "vault", 2, digest(revised), revised)
        with self.assertRaisesRegex(ValueError, "Only the governance operator"):
            self.evaluate()
        self.sdk.gl.message.sender_address = "operator"
        self.contract.register_policy("vault", "vault", 2, digest(revised), revised)
        with self.assertRaisesRegex(ValueError, "Policy version must increase"):
            self.contract.register_policy("vault", "vault", 1, digest(revised), revised)
        self.assertEqual(json.loads(self.contract.get_policy(self.policy_key))["text"], self.mandate)
        self.assertEqual(json.loads(self.contract.get_policy("vault:vault:2"))["text"], revised)
