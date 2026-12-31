x=a
{
  {
    set -T
    trap 'echo "RETURN:$?:$x" >&2' RETURN
    case "$x$1" in
      a*)
        [[ -n $x ]] && {
          for ((i=1;i<=2;i++)); do
            :
            (( n+=1 ))
            printf '%s\0' "92:$x" >&2
            [[ $x = a* ]]
            if [[ $x = b* ]]; then break; fi
          done
        } || echo "fallback:$?"
      ;&
      b*|*a) echo "also:$?:$x" ;;&
      *) echo "other:$x" ;;
    esac
    trap - RETURN
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} >>out 2>&1
echo "fd:$?"
cat out
echo "end:$?:$x"
