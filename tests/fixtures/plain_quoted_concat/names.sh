a=1; b=two; e=; printf "[%s]\n" "o_$a=v$a" "${a}x$b" "pre${e}post" "$e$e" "*$a?[x]~{p,q}" "a
b $a"
v=1; echo "a${nope}b$v"; IFS=a; w=banana; printf "[%s]\n" "x$w" "$w$w"; unset IFS
arr=(z w); declare -A m=([0]=q); declare -n r=arr n=w; echo "s$arr s$m s$r s$n" "${n}t"
declare -i i=7; declare -u u=low; declare -l l=UP; readonly ro=5; export x=ex; echo "a$i b$u c$l d$ro e$x"
