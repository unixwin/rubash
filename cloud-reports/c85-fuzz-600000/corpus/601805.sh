x=a
{
  read -r v
  (
    (
      trap 'echo "EXIT:$?:$x" >&2' EXIT
      [[ -n $x ]] && {
        outer() {
          local x=$1
          inner() {
            local v=$x
            printf '<%s>\n' "50:$x:$v"
            false
            return 3
          }
          ! inner "$x" next
          echo "fn:$?:$x"
        }
        outer "$x" b
      } || echo "fallback:$?"
      exit 0
    ) &
    wait -n -p who
    echo "wait:$?:${who:+set}"
  )
} &>out <<<"in-$x"
echo "fd:$?"
cat out
