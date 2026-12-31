x=b
! false && {
  {
    i=0
    while (( i < 3 )); do
      (( ++i ))
      if (( i > 1 )); then break; fi
      case "$x$1" in
        a*)
          trap 'echo "RETURN:$?:$x"' RETURN
          (( n+=1 ))
          printf '<%s>\n' "89:$?:$x"
          [[ $x = a* ]]
          trap - RETURN
        ;&
        b*|*a) echo "also:$?:$x" ;&
        *) echo "other:$x" ;;
      esac
      echo "iter:$?:$i"
    done
  } | while IFS= read -r v; do echo "pipe:$v"; done
  echo "pipe:$?"
} || echo "fallback:$?"
echo "end:$?:$x"
