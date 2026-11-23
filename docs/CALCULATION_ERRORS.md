# Reporting and handling calculation errors

A wrong result in a sprinkler calculation can lead to an under-designed system.
This page describes how such errors are reported, handled and announced, so users
learn about them quickly.

## For users: reporting

* Open an issue with the **Calculation error** form
  (*Issues → New issue → Calculation error*). It asks for the version, the
  standard, the wrong value and the expected value with its source.
* Do **not** upload confidential project data. A reduced drawing, a `.SPR`/`.DAT`
  export of the affected part, or a description of the network is enough.
* Watch the repository (*Watch → Custom → Releases*) to be told about fixes and
  warnings, and check [KNOWN_ISSUES.md](../KNOWN_ISSUES.md) before relying on a
  result.

## For maintainers: handling

1. **Triage within 7 days.** Every issue with the `calculation-error` label is
   looked at before any other work. Reproduce it with a test, and compare with a
   hand calculation or an approved program.
2. **If the error is confirmed:**
   * add the label `confirmed-calculation-error`;
   * add an entry `CE-<number>` to [KNOWN_ISSUES.md](../KNOWN_ISSUES.md) at once
     (what is wrong, which versions, who is affected, what to do) — before the fix,
     so users are warned while it is being fixed;
   * if the error can make a design **unsafe** (required pressure or flow too
     low, pipe too small, a standard check passing wrongly), also pin the issue
     and add a one-line warning at the top of `README.md` that links to the
     entry.
3. **Fix** it with a test that fails before the fix, publish a release, and name
   the `CE-` entry in the release notes under a **Calculation fixes** heading.
   Update the `KNOWN_ISSUES.md` entry with the fixed version, unpin the issue and
   remove the README warning.
4. **If the error is not confirmed**, answer with the reason (with the
   calculation that shows it) and close the issue.

## Labels

Create these once in the GitHub repository (*Issues → Labels*), or with the
GitHub CLI:

```console
gh label create calculation-error --color B60205 --description "A calculation result is reported as wrong"
gh label create confirmed-calculation-error --color 5C0000 --description "Confirmed wrong calculation result; listed in KNOWN_ISSUES.md"
gh label create bug --color D73A4A --description "Something does not work"
```
