x=by
if ! false; then
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      trap 'echo "ERR:$?:$x"' ERR
      set -o pipefail
      {
        {
          read -r v
          case "$x" in
            a*|b*)
              printf '%s\0' "3:$?:$x"
              false
            ;;&
            b*|*a) echo "also:$?:$x" ;;&
            *) echo "other:$x" ;;
          esac
        } &>out <<<"in-$x"
        echo "fd:$?"
        cat out
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      trap - ERR
      return "$?"
    }
    ! inner "$x" next
    echo "fn:$?:$x"
  }
  outer ab "$x"
else
  echo "no:$x"
fi
