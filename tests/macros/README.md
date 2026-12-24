# Test macros

The macro library of the bare-metal test programs
([`../baremetal`](../baremetal)), for ASMA. MIT license, like the rest of
Ferrite; SATK's own macros are not used.

So far for System/370:

| Macro | Purpose |
|---|---|
| `TBEGIN` | Start of a program: low storage with the IPL PSW and new PSWs for unexpected interruptions, the result block at `X'3000'`, the base registers GR12 (program) and GR13 (result block) |
| `TCASE n` | Begin test `n` |
| `TCHKR r,v` | Check that general register `r` contains the fullword `v` |
| `TCHKS a,l,lit` | Check that `l` bytes (1 to 8) at `a` equal the literal `lit` |
| `TCHKCC cc` | Check the condition code |
| `TEXPECT code,label` | Expect a program interruption with `code`; resume at `label` with the old PSW |
| `TNOTHERE` | A failure if reached (after an instruction that should interrupt) |
| `TEND` | All tests passed: the disabled wait `X'AAAAAA'`; the failure routine, the handlers, the literal pool |

A program looks like this:

```
NAME     TBEGIN
         TCASE 1
         LA    1,5
         AR    1,1
         TCHKR 1,10
         TCASE 2
         TEXPECT 1,T2R                 Operation exception
         DC    H'0'
         TNOTHERE
T2R      TCHKS X'2A',2,=H'1'
         TEND
*        data of the program
         END
```

Tests must not change GR12 and GR13. Code placed after `TEND`, such as
interruption handlers of the program, uses the base register of the
program.
