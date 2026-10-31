cd /tmp
for s in base new; do
  bad=0
  for round in 1 2 3 4 5; do
    for k in 1 2 3 4 5 6 7 8; do ( ./nr-$s > /tmp/nr-$s.$k.out 2>&1; echo $? > /tmp/nr-$s.$k.rc ) & done
    wait
    for k in 1 2 3 4 5 6 7 8; do [ "$(cat /tmp/nr-$s.$k.rc)" != 0 ] && bad=$((bad+1)) && cat /tmp/nr-$s.$k.out | head -3; done
  done
  echo "$s: $bad bad of 40"
done
