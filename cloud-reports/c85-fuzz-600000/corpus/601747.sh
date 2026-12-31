x=ax
{
  read -r v
  (
    set -m
    (
      case "$x" in
        [ab]*)
          outer() {
            local x=$1
            inner() {
              local x=$1
              v=$(
                x+=z
                printf '%s ' "77:$x" >&2
                false
              )
              echo "sub:$?:$v"
              return 3
            }
            inner a "$x" || echo "caught:$?"
            echo "fn:$?:$x"
          }
          outer a b
        ;;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      exit 0
    ) &
    wait -f %+
    echo "wait:$?"
  )
} 3>out 2>&1 >&3 <<<"in-$x"
echo "fd:$?"
cat out
exit "$?"
