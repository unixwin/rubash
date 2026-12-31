x=b
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      case "$x$i" in
        a|b?)
          set -E
          trap 'echo "ERR:$?:$x"' ERR
          if [[ $x = a* ]]; then
            x+=z
            printf '%s ' "21:$?:$x"
            echo "err:$x" >&2
          else
            echo "no:$x"
          fi
          trap - ERR
        ;;
        b*|*a) echo "also:$?:$x" ;;&
        *) echo "other:$x" ;;
      esac
      return 3
    }
    ! inner b
    echo "fn:$?:$x"
  }
  outer a b
} 2>&1 >out <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
