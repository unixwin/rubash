x=ab
set -o pipefail
{
  case "$x$1" in
    [ab]*)
      for i in 1 2 3; do
        (( n+=1 ))
        printf '%s\n' "99:$x:$1:$#"
        :
        if [[ $x = b* ]]; then break; fi
        :
      done
    ;&
    b*|*a) echo "also:$?:$x" ;;
    *) echo "other:$x" ;;
  esac
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
exit "$?"
