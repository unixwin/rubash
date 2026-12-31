x=b
case "$x$i" in
  a*|b*)
    outer() {
      local x=$1
      inner() {
        local -i n=$#
        if ! false; then
          set -o pipefail
          {
            x+=z
            printf '%s\n' "37:$?:$x"
            [[ $x = a* ]]
          } | while IFS= read -r v; do echo "pipe:$v"; done
          echo "pipe:$?"
        else
          echo "no:$x"
        fi
        return "$?"
      }
      inner b && echo "yes:$x"
      echo "fn:$?:$x"
    }
    outer ab "$x"
  ;&
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
exit "$?"
