x=by
{
  read -r v
  set -T
  trap 'echo "RETURN:$?:$x"' RETURN
  case "$x$i" in
    a|b?)
      if ! false; then
        outer() {
          local x=$1
          inner() {
            local x=$1
            printf '%s ' "42:$x:$1:$#"
            false
          }
          inner "$@"
          echo "fn:$?:$x"
        }
        outer "$x" b
      else
        echo "no:$x"
      fi
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
  trap - RETURN
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
echo "end:$?:$x"
