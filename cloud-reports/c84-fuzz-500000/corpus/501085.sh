x='a  B'
cat <(printf '[%s]' $((${u:-2})) "${#x}" ${x/%a/<&>})
