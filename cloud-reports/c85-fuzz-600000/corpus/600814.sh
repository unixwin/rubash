x=ax
{
  read -r v
  trap 'echo "ERR:$?:$x"' ERR
  (
    (
      case "$x" in
        [ab]*)
          outer() {
            local x=$1
            inner() {
              local v=$x
              x+=z
              printf '%s\0' "84:$x" >&2
              :
              return 3
            }
            ! inner b
            echo "fn:$?:$x"
          }
          outer bx
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      exit "$?"
    ) &
    wait "$!"
    echo "wait:$?"
  )
  trap - ERR
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
