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
import signal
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

    def test_a_leaf_that_varies_has_its_bounds(self):
        entry = {'path': '*', 'ferrite': {'total': 7, 'cc': 1}, 'varies': {'total': [7, 9]}}
        for total in (6, 10, 0, None, True, '8'):
            self.assertFalse(self.compare({'total': 9, 'cc': 0}, {'total': total, 'cc': 1},
                                          entry)[0], total)
        for total in (7, 8, 9):
            self.assertTrue(self.compare({'total': 9, 'cc': 0}, {'total': total, 'cc': 1}, entry)[0])
        # Only what differs is counted.
        for total, n in ((8, 2), (9, 1)):
            self.assertIn(' %d known differences' % n,
                          self.compare({'total': 9, 'cc': 0}, {'total': total, 'cc': 1}, entry)[1])
        self.assertFalse(self.compare({'total': 9, 'cc': 0}, {'total': 8, 'cc': 2}, entry)[0])
        self.assertFalse(self.compare({'total': 9, 'cc': 0}, {'cc': 1}, entry)[0])

    def test_an_entry_without_a_difference_fails(self):
        for entry in ({'path': 'cc', 'ferrite': 0}, {'path': 'cc', 'ferrite': 1},
                      {'path': 'no such', 'ferrite': 1},
                      {'case': 'no such', 'path': '*', 'ferrite': 1}):
            fits, said = self.compare({'cc': 0}, {'cc': 0}, entry)
            self.assertFalse(fits, said)

    def test_what_looks_equal(self):
        for hercules, ferrite in (({'x': None}, {}), ({'x': {}}, {}), ({'x': {}}, {'x': []}),
                                  ({'x': 1}, {'x': True}), ({'x': False}, {'x': 0})):
            self.assertFalse(self.compare(hercules, ferrite)[0], (hercules, ferrite))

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
                        self.assertRegex(e['why'], r'G[ACX]\d\d-\d{4}(-\d+)? (pp?\. |Fig\. )\d')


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

    def test_an_error_message_that_is_waited_for(self):
        self.assertEqual(Child('FE0302E no').wait_for('FE0302E', 1), ['no'])
        with self.assertRaisesRegex(machine.FerriteError, 'FE0302E no'):
            Child('FE0302E no').wait_for('FE0306I', 1)

    def test_ferrite_ends_within_a_reply(self):
        m = Child('FE0306I 000000  00', None)
        with self.assertRaisesRegex(machine.FerriteError, 'ferrite ended'):
            m.wait_for('FE0306I', 1, 2)

    def test_a_reply_that_stops(self):
        with self.assertRaisesRegex(machine.FerriteError, '1 of 2 lines'):
            Child('FE0306I 000000  00').wait_for('FE0306I', 0.1, 2)

    def test_a_reply_that_has_come_is_read_after_the_time(self):
        """As on a busy host, where the tool itself is late."""
        m = Child('FE0219I a client', 'FE0306I 000000  00', '        000010  11')
        self.assertEqual(m.wait_for('FE0306I', 0, 2), ['000000  00', '000010  11'])

    def test_the_further_lines_of_another_message(self):
        words = ' '.join(['00000000'] * 4)
        for like, first, other in ((machine.STORAGE, '000000  ' + words, '000010  ' + words),
                                   (machine.ALTERED, '0007FF  1 byte altered',
                                    '000800 (real 000000, absolute 000800)  15 bytes altered')):
            m = Child('FE0306I ' + first, 'FE0219I a client', '        and more of it',
                      '        FACADE and more', '        ' + other)
            self.assertEqual(m.wait_for('FE0306I', 1, 2, like), [first, other])

    def test_a_reply_with_storage_that_is_not_there(self):
        m = Child('FE0306I 0FFFF0  ' + ' '.join(['00000000'] * 4), '        100000  beyond storage')
        with self.assertRaisesRegex(machine.FerriteError, '100000  beyond storage'):
            m.wait_for('FE0306I', 60, 2, machine.STORAGE)

    def test_other_messages_do_not_put_the_end_off(self):
        class Chatter:
            """A queue with an unrelated message each 5 ms, for 3 s."""
            until = time.monotonic() + 3

            def qsize(self):
                return 1

            def get_nowait(self):
                return self.get(0)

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


class Clock:
    """The time for check_all: LIMIT is over as soon as it has slept."""

    def __init__(self, process):
        self.now, self.process = 0, process

    def monotonic(self):
        return self.now

    def sleep(self, _):
        self.process.returncode = 0
        self.now = devrec.LIMIT + 1


class Ended:
    """A check that ends well, seen only when LIMIT is over."""
    returncode, pid = None, 0

    def wait(self):
        return self.returncode

    def poll(self):
        return self.returncode


class Held:
    """The time for check_all: it stands still until `ready` says yes, and
    then LIMIT is over. So a slow host changes nothing; a test that waits
    in vain ends after two minutes."""

    def __init__(self, ready):
        self.now, self.ready, self.end = 0, ready, time.monotonic() + 120

    def monotonic(self):
        if not self.now and (self.ready() or time.monotonic() > self.end):
            self.now = devrec.LIMIT + 1
        return self.now

    sleep = staticmethod(time.sleep)


def written(path):
    """Whether the file has a whole line."""
    try:
        with open(path) as f:
            return f.read().endswith('\n')
    except FileNotFoundError:
        return False


def free(port):
    """Whether nobody listens at the port."""
    try:
        socket.create_server(('127.0.0.1', port)).close()
        return True
    except OSError:
        return False


def wait_until(ready):
    """Waits for `ready`, for a minute at most."""
    end = time.monotonic() + 60
    while not ready() and time.monotonic() < end:
        time.sleep(0.05)


class Tool(unittest.TestCase):
    def test_a_check_that_has_ended_is_not_late(self):
        process, out = Ended(), io.StringIO()
        with mock.patch.object(devrec, 'DEVICES', ('ctci',)), \
                mock.patch.object(devrec, 'time', Clock(process)), \
                mock.patch.object(devrec.subprocess, 'Popen', lambda *a, **k: process), \
                mock.patch.object(devrec.os, 'waitid', lambda *_: None, create=True), \
                contextlib.redirect_stdout(out):
            self.assertTrue(devrec.check_all('ferrite'), out.getvalue())

    @unittest.skipUnless(hasattr(os, 'killpg'), 'process groups')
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
                        '    machine = ("import socket, time;"\n'
                        '               "s = socket.create_server((\'127.0.0.1\', 0));"\n'
                        '               "print(s.getsockname()[1], flush=True);"\n'
                        '               "time.sleep(300)")\n'
                        '    subprocess.Popen([sys.executable, "-c", machine],\n'
                        '                     stdout=open(%r, "w"))\n'
                        '    time.sleep(300)\n' % note)
            out = io.StringIO()

            def ready():
                """The port is known, and the others are done."""
                return written(note) and all('the check of %s\n' % device in out.getvalue()
                                             for device in devrec.DEVICES if device != 'ctce')
            with mock.patch.object(devrec, '__file__', tool), \
                    mock.patch.object(devrec, 'time', Held(ready)), \
                    contextlib.redirect_stdout(out):
                self.assertFalse(devrec.check_all('ferrite'))
            self.assertTrue(ready(), out.getvalue())
            with open(note) as f:
                port = int(f.read())
            # The port of the check's machine is free: it has ended too.
            wait_until(lambda: free(port))
            self.assertTrue(free(port), 'the machine of the check runs on')
        said = out.getvalue()
        for device in devrec.DEVICES:
            self.assertIn('the check of %s' % device, said)
            self.assertIn('%s  %s\n' % ('FAIL' if device == 'ctce' else 'PASS', device), said)

    @unittest.skipUnless(hasattr(os, 'killpg'), 'a signal that a check can take')
    def test_a_check_that_is_ended_says_where_its_directory_is(self):
        """The tool itself, with a device whose cases never end."""
        with tempfile.TemporaryDirectory() as d:
            begun, closed = os.path.join(d, 'begun'), os.path.join(d, 'closed')
            tool, out = os.path.join(d, 'tool.py'), io.StringIO()
            with open(tool, 'w') as f:
                f.write('import sys\n'
                        'sys.path.append(%r)\n'
                        'import devrec\n'
                        'sys.path.insert(0, %r)\n'
                        'sys.exit(devrec.main(sys.argv))\n' % (devrec.HERE, d))
            with open(os.path.join(d, 'ctce.py'), 'w') as f:
                f.write('import time\n'
                        'def run(backend, binary, work):\n'
                        '    try:\n'
                        '        print(work, file=open(%r, "w"), flush=True)\n'
                        '        time.sleep(300)\n'
                        '    finally:\n'
                        '        open(%r, "w").close()\n' % (begun, closed))
            with mock.patch.object(devrec, '__file__', tool), \
                    mock.patch.object(devrec, 'DEVICES', ('ctce',)), \
                    mock.patch.object(devrec, 'time', Held(lambda: written(begun))), \
                    mock.patch.dict(os.environ, TMPDIR=d), \
                    contextlib.redirect_stdout(out):
                self.assertFalse(devrec.check_all('ferrite'))
            said = out.getvalue()
            self.assertTrue(written(begun), said)
            with open(begun) as f:
                work = f.read().strip()
            self.assertIn('its directory is kept: %s\n' % work, said)
            self.assertIn('ctce: not done within', said)
            self.assertTrue(os.path.isdir(work))
            self.assertTrue(os.path.exists(closed), 'the machine was not closed')

    @unittest.skipUnless(hasattr(os, 'killpg'), 'process groups')
    def test_no_machine_is_left(self):
        """Neither by a check that ends without closing it, nor when the
        tool itself is ended, by any signal and also by two."""
        with tempfile.TemporaryDirectory() as d:
            note, tool = os.path.join(d, 'child'), os.path.join(d, 'tool.py')
            with open(tool, 'w') as f:
                f.write('import subprocess, sys, time\n'
                        'sys.path.append(%r)\n'
                        'import devrec\n'
                        'if sys.argv[2] == "all":\n'
                        '    devrec.__file__, devrec.DEVICES = __file__, ("ctce",)\n'
                        '    sys.exit(devrec.main(sys.argv))\n'
                        'print("the check of", sys.argv[2], flush=True)\n'
                        'machine = ("import socket, time;"\n'
                        '           "s = socket.create_server((\'127.0.0.1\', 0));"\n'
                        '           "print(s.getsockname()[1], flush=True);"\n'
                        '           "time.sleep(300)")\n'
                        'subprocess.Popen([sys.executable, "-c", machine],\n'
                        '                 stdout=open(%r, "w"))\n'
                        'while sys.argv[3].endswith("hangs") or not open(%r).read():\n'
                        '    time.sleep(0.05)\n' % (devrec.HERE, note, note))
            for signals in ((), (signal.SIGTERM,), (signal.SIGHUP,), (signal.SIGINT, signal.SIGINT)):
                with self.subTest(signals=signals):
                    if os.path.exists(note):
                        os.remove(note)
                    p = subprocess.Popen([sys.executable, tool, 'check', 'all',
                                          'hangs' if signals else 'ends'],
                                         stdout=subprocess.PIPE, stderr=subprocess.DEVNULL,
                                         text=True)
                    if signals:
                        wait_until(lambda: written(note))
                        for number in signals:
                            p.send_signal(number)
                    said = p.communicate(timeout=120)[0]
                    self.assertEqual(p.returncode, 1 if signals else 0)
                    self.assertIn('the check of ctce\n', said)
                    with open(note) as f:
                        port = int(f.read())
                    wait_until(lambda: free(port))
                    self.assertTrue(free(port), 'the machine runs on')

    @unittest.skipUnless(hasattr(os, 'killpg'), 'process groups')
    def test_only_a_group_of_its_own_is_killed(self):
        """While the exit code of a check is not fetched, its number is not
        another's; after that nothing is killed."""
        for ends in (True, False):
            with self.subTest(ends=ends):
                p = subprocess.Popen([sys.executable, '-c',
                                      'pass' if ends else 'import time; time.sleep(300)'],
                                     start_new_session=True)
                if ends:
                    wait_until(lambda: devrec.ended(p))
                with mock.patch.object(devrec.os, 'killpg') as kill:
                    kill.side_effect = lambda *_: self.assertIsNone(p.returncode)
                    devrec.end(p)
                    devrec.end(p)
                kill.assert_called_once_with(p.pid, signal.SIGKILL)
                self.assertEqual(p.returncode, 0 if ends else -signal.SIGTERM)

    @unittest.skipUnless(hasattr(os, 'killpg'), 'process groups')
    def test_a_check_that_ends_before_it_is_asked(self):
        """Its machine is ended all the same: when the tool is ended, which
        asks all checks first, and when end() has just seen it run."""
        code = ('import subprocess, sys\n'
                'subprocess.Popen([sys.executable, "-c", "import socket, time;"\n'
                '                  "s = socket.create_server((\'127.0.0.1\', 0));"\n'
                '                  "print(s.getsockname()[1], flush=True);"\n'
                '                  "time.sleep(300)"])\n')
        for seen in ((), (False,)):
            with self.subTest(seen=seen), tempfile.TemporaryDirectory() as d:
                note = os.path.join(d, 'child')
                with open(note, 'w') as f:
                    p = subprocess.Popen([sys.executable, '-c', code], stdout=f,
                                         start_new_session=True)
                ended, seen = devrec.ended, list(seen)
                wait_until(lambda: written(note) and ended(p))
                if not seen:
                    devrec.ask(p)
                with mock.patch.object(devrec, 'ended',
                                       lambda q: seen.pop() if seen else ended(q)):
                    devrec.end(p)
                with open(note) as f:
                    port = int(f.read())
                wait_until(lambda: free(port))
                self.assertTrue(free(port), 'the machine runs on')
                self.assertEqual(p.returncode, 0)

    @unittest.skipUnless(hasattr(os, 'killpg'), 'process groups')
    def test_a_closed_terminal_leaves_no_check(self):
        """The tool is ended and cannot print, and its checks do not end
        when they are asked to."""
        class Closed(io.StringIO):
            def write(self, _):
                raise BrokenPipeError

        with tempfile.TemporaryDirectory() as d:
            tool = os.path.join(d, 'tool.py')
            notes = [os.path.join(d, device) for device in devrec.DEVICES]
            with open(tool, 'w') as f:
                f.write('import os, signal, socket, sys, time\n'
                        'signal.signal(signal.SIGTERM, signal.SIG_IGN)\n'
                        's = socket.create_server(("127.0.0.1", 0))\n'
                        'with open(os.path.join(%r, sys.argv[2]), "w") as f:\n'
                        '    print(s.getsockname()[1], file=f)\n'
                        'time.sleep(300)\n' % d)
            clock = mock.Mock(monotonic=lambda: 0)

            def sleep(_):
                clock.sleep = time.sleep
                wait_until(lambda: all(map(written, notes)))
                raise SystemExit
            clock.sleep = sleep
            with mock.patch.object(devrec, '__file__', tool), \
                    mock.patch.object(devrec, 'time', clock), \
                    mock.patch.object(devrec, 'GRACE', 0.1), \
                    contextlib.redirect_stdout(Closed()), \
                    self.assertRaises(BrokenPipeError):
                devrec.check_all('ferrite')
            for note in notes:
                with open(note) as f:
                    port = int(f.read())
                self.assertTrue(free(port), '%s runs on' % os.path.basename(note))

    def test_a_program_by_its_name_on_the_path(self):
        with tempfile.TemporaryDirectory() as d:
            there = os.path.join(d, 'devrec-test.exe')
            with open(there, 'w'):
                os.chmod(there, 0o755)
            with mock.patch.dict(os.environ, PATH=d):
                self.assertEqual(devrec.program('devrec-test.exe'), there)
        self.assertEqual(devrec.program(os.path.join('target', 'ferrite')),
                         os.path.join(os.getcwd(), 'target', 'ferrite'))


if __name__ == '__main__':
    unittest.main()
