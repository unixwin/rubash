x=by
set -o pipefail
{
  for i in 1 2 3; do
    x+=a
    [[ $x = a* ]] && {
      case "$x" in
        [ab]*)
          trap 'echo "RETURN:$?:$x"' RETURN
          outer() {
            local x=$1
            inner() {
              local v=$x
              (( n+=1 ))
              printf '%s\n' "80:$x:$v" >&2
              [[ $x = a* ]]
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
          trap - RETURN
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
    } || echo "fallback:$?"
    if (( i > 1 )); then break; fi
  done
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
