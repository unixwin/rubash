x=ab
if ! false; then
  case "$x$i" in
    [ab]*)
      set -T
      trap 'echo "RETURN:$?:$x" >&2' RETURN
      {
        read -r v
        outer() {
          local x=$1
          inner() {
            local -i n=$#
            v=$(
              x+=z
              printf '<%s>\n' "86:$x:$1:$#" >&2
              false
            )
            echo "sub:$?:$v"
            return 0
          }
          ! inner a "$x"
          echo "fn:$?:$x"
        }
        outer "$x" b
      } >>out 2>&1 <<<"in-$x"
      echo "fd:$?"
      while IFS= read -r v; do echo "file:$v"; done <out
      trap - RETURN
    ;&
    b*|*a) echo "also:$?:$x" ;;&
    *) echo "other:$x" ;;
  esac
else
  echo "no:$x"
fi
echo "end:$?:$x"
