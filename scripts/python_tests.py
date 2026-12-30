"""Run one test suite in its own interpreter and retain stable unittest IDs."""
import json
from pathlib import Path
import sys
import unittest


class Inventory(unittest.TextTestResult):
    def startTestRun(self):
        self.names = []

    def startTest(self, test):
        self.names.append(test.id())
        super().startTest(test)


def run(folder, output):
    suite = unittest.defaultTestLoader.discover(folder, pattern='test_*.py')
    expected = suite.countTestCases()
    result = unittest.TextTestRunner(verbosity=2, buffer=True, resultclass=Inventory).run(suite)
    if not result.wasSuccessful():
        return 1
    if not expected or len(result.names) != expected or len(set(result.names)) != expected:
        raise ValueError(f'Incomplete or duplicate Python test results in {folder}')
    ignored = {case.id() for case, _ in result.skipped + result.expectedFailures}
    output.write_text(json.dumps({'passed': sorted(set(result.names) - ignored),
                                 'ignored': sorted(ignored)}), encoding='utf8')
    return 0


if __name__ == '__main__':
    sys.exit(run(sys.argv[1], Path(sys.argv[2])))
