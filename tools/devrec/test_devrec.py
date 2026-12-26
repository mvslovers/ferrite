"""The tests of the tool itself: that its comparison lets nothing through
that expected/ does not explain, and that a machine that ends or hangs is
told as what it is. They need Python 3 alone:

    python3 -m unittest discover -s tools/devrec"""
import contextlib
import glob
import io
import json
import os
import queue
import re
import socket
import subprocess
import sys
import tempfile
import time
import unittest
from unittest import mock

import ctct
import devrec
import machine


def interruptions(*status):
    return [{'dev': '0500', 'status': s} for s in status]


class Compared(unittest.TestCase):
    """compare() of one case, with the entries of expected/ given."""

    def compare(self, hercules, ferrite, *entries):
        """Whether the check passes, and what it says."""
        with tempfile.TemporaryDirectory() as here:
            os.mkdir(os.path.join(here, 'expected'))
            with open(os.path.join(here, 'expected', 'ctci.json'), 'w') as f:
                json.dump({'differences': [dict({'case': 'c', 'kind': 'ferrite', 'why': 'WHY'}, **e)
                                           for e in entries]}, f)
            out = io.StringIO()
            with mock.patch.object(devrec, 'HERE', here), contextlib.redirect_stdout(out):
                fits = devrec.compare('ctci', {'cases': {'c': hercules}}, {'cases': {'c': ferrite}})
        return fits, out.getvalue()

    def test_an_expected_difference_passes(self):
        fits, said = self.compare({'cc': 0, 'ints': interruptions('0c00')}, {'cc': 1},
                                  {'path': '*', 'ferrite': {'cc': 1}})
        self.assertTrue(fits, said)
        self.assertIn('known: WHY', said)

    def test_an_index_is_not_the_beginning_of_another(self):
        hercules = {'ints': interruptions(*['0c00'] * 11)}
        ferrite = {'ints': interruptions(*['0c00'] * 11)}
        ferrite['ints'][1]['status'] = '0c40'
        entry = {'path': 'ints[1', 'ferrite': '0c40'}
        whole = {'path': 'ints[1]', 'ferrite': {'dev': '0500', 'status': '0c40'}}
        self.assertTrue(self.compare(hercules, ferrite, whole)[0])
        ferrite['ints'][10]['status'] = '0e00'
        for e in (entry, whole):
            fits, said = self.compare(hercules, ferrite, e)
            self.assertFalse(fits, said)
            self.assertIn("ints[10].status: Hercules '0c00', Ferrite '0e00'", said)

    def test_a_key_is_not_the_beginning_of_another(self):
        fits, said = self.compare({'partner': 1, 'partner after': 1},
                                  {'partner': 2, 'partner after': 2},
                                  {'path': 'partner', 'ferrite': 2})
        self.assertFalse(fits, said)
        self.assertIn('partner after: Hercules 1, Ferrite 2', said)

    def test_an_entry_for_a_whole_case_holds_ferrites_values(self):
        entry = {'path': '*', 'ferrite': {'cc': 1, 'status': '0c00', 'text': 'A'}}
        hercules = {'cc': 0, 'text': 'A'}
        self.assertTrue(self.compare(hercules, {'cc': 1, 'status': '0c00', 'text': 'A'}, entry)[0])
        for ferrite, leaf in (({'cc': 1, 'status': '0e00', 'text': 'A'}, 'status'),
                              ({'cc': 1, 'text': 'A'}, 'status'),
                              ({'cc': 1, 'status': '0c00', 'text': 'B'}, 'text'),
                              ({'cc': 1, 'status': '0c00', 'text': 'A', 'more': 1}, 'more')):
            fits, said = self.compare(hercules, ferrite, entry)
            self.assertFalse(fits, said)
            self.assertIn('c: %s: ' % leaf, said)

    def test_a_leaf_that_varies_alone_may_have_any_value(self):
        entry = {'path': '*', 'ferrite': {'total': 7, 'cc': 1}, 'varies': ['total']}
        for total in (7, 8, 9):
            self.assertTrue(self.compare({'total': 9, 'cc': 0}, {'total': total, 'cc': 1}, entry)[0])
        self.assertFalse(self.compare({'total': 9, 'cc': 0}, {'total': 8, 'cc': 2}, entry)[0])
        self.assertFalse(self.compare({'total': 9, 'cc': 0}, {'cc': 1}, entry)[0])

    def test_an_entry_without_a_difference_fails(self):
        for entry in ({'path': 'cc', 'ferrite': 0}, {'path': 'cc', 'ferrite': 1},
                      {'path': 'no such', 'ferrite': 1},
                      {'case': 'no such', 'path': '*', 'ferrite': 1}):
            fits, said = self.compare({'cc': 0}, {'cc': 0}, entry)
            self.assertFalse(fits, said)

    def test_nothing_is_not_null(self):
        self.assertFalse(self.compare({'cc': None}, {})[0])

    def test_an_entry_has_to_say_what_ferrite_gives(self):
        self.assertFalse(self.compare({'cc': 0}, {'cc': 1}, {'path': '*'})[0])


class Expected(unittest.TestCase):
    """The files of expected/ and ref/."""

    def test_the_entries_are_whole(self):
        for device in devrec.DEVICES:
            with open(os.path.join(devrec.HERE, 'expected', device + '.json')) as f:
                entries = json.load(f)['differences']
            for e in entries:
                with self.subTest(device=device, case=e['case'], path=e['path']):
                    self.assertIn(e['kind'], ('ferrite', 'hercules'))
                    self.assertIn('ferrite', e)
                    if e['kind'] == 'hercules':
                        # The manual by its form number, and the page or figure.
                        self.assertRegex(e['why'], r'G[AC]\d\d-\d{4}(-\d+)? (pp?\. |Fig\. )\d')


class Child:
    """A machine whose messages are given: `wait_for` alone."""

    def __init__(self, *lines):
        self.messages = queue.Queue()
        for line in lines:
            self.messages.put(line)

    wait_for = machine.Ferrite.wait_for


class Messages(unittest.TestCase):
    def test_the_lines_of_a_reply(self):
        m = Child('FE0219I a client', 'FE0306I 000000  00', '        000010  11')
        self.assertEqual(m.wait_for('FE0306I', 1, 2), ['000000  00', '000010  11'])

    def test_a_message_between_the_lines_of_a_reply(self):
        m = Child('FE0306I 000000  00', 'FE0219I a client', '        000010  11')
        self.assertEqual(m.wait_for('FE0306I', 1, 2), ['000000  00', '000010  11'])

    def test_ferrite_ends_within_a_reply(self):
        m = Child('FE0306I 000000  00', None)
        with self.assertRaisesRegex(machine.FerriteError, 'ferrite ended'):
            m.wait_for('FE0306I', 1, 2)

    def test_a_reply_that_stops(self):
        with self.assertRaisesRegex(machine.FerriteError, '1 of 2 lines'):
            Child('FE0306I 000000  00').wait_for('FE0306I', 0.1, 2)

    def test_other_messages_do_not_put_the_end_off(self):
        class Chatter:
            """A queue with an unrelated message each 5 ms, for 3 s."""
            until = time.monotonic() + 3

            def get(self, timeout):
                if time.monotonic() > self.until:
                    raise queue.Empty
                time.sleep(0.005)
                return 'FE0218W the partner closed the connection'

        m, begun = Child(), time.monotonic()
        m.messages = Chatter()
        with self.assertRaisesRegex(machine.FerriteError, 'no FE0306I within'):
            m.wait_for('FE0306I', 0.2)
        self.assertLess(time.monotonic() - begun, 2)


class Partners(unittest.TestCase):
    def test_a_partner_no_machine_connected_to(self):
        for end in (ctct.Partner.close, ctct.Partner.reset):
            s = socket.create_server(('127.0.0.1', 0))
            port = s.getsockname()[1]
            s.close()
            end(ctct.Partner(port))
            # Its port is free again.
            socket.create_server(('127.0.0.1', port)).close()

    def test_a_start_that_fails_leaves_no_partner(self):
        ports = ctct.ports()
        with mock.patch.object(ctct, 'ports', lambda: ports), \
                mock.patch.object(machine, 'Ferrite', side_effect=machine.FerriteError('no')):
            with self.assertRaises(machine.FerriteError):
                ctct.start('ferrite', 'ferrite', 'nowhere')
        for port in (ports + 1000, ports + 1001):
            socket.create_server(('127.0.0.1', port)).close()


class Tool(unittest.TestCase):
    def test_a_check_that_hangs_does_not_cost_the_others(self):
        """Each check is a program of this test's: `ctce` starts a process
        and hangs, the others say their name and end."""
        with tempfile.TemporaryDirectory() as d:
            note = os.path.join(d, 'child')
            tool = os.path.join(d, 'tool.py')
            with open(tool, 'w') as f:
                f.write('import subprocess, sys, time\n'
                        'print("the check of", sys.argv[2], flush=True)\n'
                        'if sys.argv[2] == "ctce":\n'
                        '    p = subprocess.Popen(["sleep", "60"])\n'
                        '    open(%r, "w").write(str(p.pid))\n'
                        '    time.sleep(60)\n' % note)
            out, begun = io.StringIO(), time.monotonic()
            with mock.patch.object(devrec, '__file__', tool), \
                    mock.patch.object(devrec, 'LIMIT', 3, create=True), \
                    contextlib.redirect_stdout(out):
                self.assertFalse(devrec.check_all('ferrite'))
            self.assertLess(time.monotonic() - begun, 30)
            with open(note) as f:
                child = f.read()
            state = subprocess.run(['ps', '-o', 'stat=', '-p', child], capture_output=True,
                                   text=True).stdout.strip()
            self.assertIn(state[:1], ('', 'Z'), 'the machine of the check runs on')
        said = out.getvalue()
        for device in devrec.DEVICES:
            self.assertIn('the check of %s' % device, said)
            self.assertIn('%s  %s\n' % ('FAIL' if device == 'ctce' else 'PASS', device), said)

    def test_a_program_by_its_name_on_the_path(self):
        self.assertEqual(devrec.program(os.path.basename(sys.executable)),
                         os.path.abspath(devrec.shutil.which(os.path.basename(sys.executable))))
        self.assertEqual(devrec.program(os.path.join('target', 'ferrite')),
                         os.path.join(os.getcwd(), 'target', 'ferrite'))


if __name__ == '__main__':
    unittest.main()
