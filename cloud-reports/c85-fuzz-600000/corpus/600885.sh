x=ax
{
  read -r v
  trap 'echo "ERR:$?:$x" >&2' ERR
  (
    set -m
    (
      case "$x$i" in
        a|b?)
          outer() {
            local x=$1
            inner() {
              local v=$x
              if [[ $x = a* ]]; then
                (( n+=1 ))
                printf '%s\n' "61:$x:$1:$#" >&2
                (( n % 2 ))
              else
                echo "no:$x"
              fi
            }
            ! inner a "$x"
            echo "fn:$?:$x"
          }
          outer "$x" b
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
    ) &
    wait %1
    echo "wait:$?"
  )
  trap - ERR
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
