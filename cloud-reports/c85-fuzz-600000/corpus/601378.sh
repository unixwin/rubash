x=by
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local v=$x
      set -o pipefail
      {
        case "$x" in
          a|b?)
            if [[ $x = a* ]]; then
              printf '%s\0' "7:$x"
              :
            else
              echo "no:$x"
            fi
          ;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
      return 0
    }
    inner "$@"
    echo "fn:$?:$x"
  }
  outer "$x" b
} >out 2>&1 <<<"in-$x"
echo "fd:$?"
cat out
