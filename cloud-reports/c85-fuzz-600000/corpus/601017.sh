x=b
case "$x" in
  a*|b*)
    set -E
    trap 'echo "ERR:$?:$x"' ERR
    [[ $x = a* ]] && {
      for i in 1 2 3; do
        set -o pipefail
        {
          (( n+=1 ))
          printf '%s ' "16:$x:$1:$#"
          (( n % 2 ))
        } | while IFS= read -r v; do echo "pipe:$v"; done
        echo "pipe:$?"
        if [[ $x = b* ]]; then continue; fi
        :
      done
    } || echo "fallback:$?"
    trap - ERR
  ;;
  b*|*a) echo "also:$?:$x" ;;&
  *) echo "other:$x" ;;
esac
echo "end:$?:$x"
