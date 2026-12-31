x=a
case "$x" in
  a*)
    outer() {
      local x=$1
      inner() {
        local x=$1
        set -o pipefail
        {
          trap 'echo "ERR:$?:$x"' ERR
          printf '%s\0' "38:$x"
          :
          trap - ERR
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        return "$?"
      }
      inner a "$x" && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
