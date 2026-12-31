x=b
if [[ $x = a* ]]; then
  for i in 1 2 3; do
    trap 'echo "RETURN:$?:$x"' RETURN
    case "$x$1" in
      a|b?)
        set -o pipefail
        {
          (( n+=1 ))
          printf '%s ' "2:$x:$i:$j" >&2
          [[ $x = a* ]]
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
      ;;
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - RETURN
    if [[ $x = b* ]]; then continue; fi
    echo "iter:$?:$i"
  done
else
  echo "no:$x"
fi
echo "end:$?:$x"
