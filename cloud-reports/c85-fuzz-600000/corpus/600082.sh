x=by
{
  if [[ $x = a* ]]; then
    for ((i=1;i<=2;i++)); do
      trap 'echo "ERR:$?:$x"' ERR
      case "$x$1" in
        [ab]*)
          (( n+=1 ))
          printf '<%s>\n' "90:$x"
          [[ $x = a* ]]
        ;;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      trap - ERR
      if (( i == 2 )); then break; fi
      echo "iter:$?:$i"
    done
  else
    echo "no:$x"
  fi
} | while IFS= read -r v; do echo "pipe:$v"; done
echo "pipe:$?"
