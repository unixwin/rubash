x=ax
case "$x" in
  a*)
    set -o pipefail
    {
      trap 'echo "ERR:$?:$x"' ERR
      (( n+=1 ))
      printf '%s ' "93:$x:$1:$#"
      [[ $x = a* ]]
      trap - ERR
    } | while IFS= read -r v; do echo "pipe:$v"; done
    echo "pipe:$?"
  ;&
  b*|*a) echo "also:$?:$x" ;&
  *) echo "other:$x" ;;
esac
exit "$?"
