x=ax
set -o pipefail
{
  outer() {
    local x=$1
    inner() {
      local -i n=$#
      set -T
      trap 'echo "DEBUG:$?:$x" >&2' DEBUG
      case "$x$1" in
        a*)
          if ! false; then
            (( n+=1 ))
            printf '%s\n' "38:$x" >&2
            echo "err:$x" >&2
          else
            echo "no:$x"
          fi
        ;&
        b*|*a) echo "also:$?:$x" ;;
        *) echo "other:$x" ;;
      esac
      trap - DEBUG
      return "$?"
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer a b
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
