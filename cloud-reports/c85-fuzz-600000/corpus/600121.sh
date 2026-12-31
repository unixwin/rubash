x=ax
{
  read -r v
  outer() {
    local x=$1
    inner() {
      local x=$1
      set -o pipefail
      {
        case "$x" in
          a*)
            (( n+=1 ))
            printf '%s\n' "15:$x:$1:$#" >&2
            (( n % 2 ))
          ;;&
          b*|*a) echo "also:$?:$x" ;;&
          *) echo "other:$x" ;;
        esac
      } | while IFS= read -r v; do echo "pipe:$v"; done
      echo "pipe:$?"
    }
    inner "$x" next || echo "caught:$?"
    echo "fn:$?:$x"
  }
  outer ab "$x"
} >>out 2>&1 <<<"in-$x"
echo "fd:$?"
while IFS= read -r v; do echo "file:$v"; done <out
