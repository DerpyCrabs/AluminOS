import unittest
from video_clock import verify


class ClockPlayback(unittest.TestCase):
    def test_boundary_requires_fresh_time_and_continued_rendering(self):
        def sample(seconds,reason):
            return f'AluminOS-kvm-wall-clock source=kvm-clock-pairing status=0 unix-ns={(1000+seconds)*10**9} paired-ns={(7+seconds)*10**9} received-ns={(7+seconds)*10**9+1} origin-ns=7000000000 reason={reason}\n'
        first=sample(0,1)+'gpu-painting backend=ganesh-vulkan frame=1\n'
        boundary=first+sample(450,2)
        self.assertIsNone(verify(boundary+'gpu-painting backend=ganesh-vulkan frame=30000\n'))
        complete=boundary+sample(480,4)+'gpu-painting backend=ganesh-vulkan frame=30000\n'
        self.assertTrue(verify(complete)['verified'])
        self.assertIsNone(verify(complete.replace('frame=30000','frame=100')))
        self.assertIsNone(verify(complete.replace('reason=2','reason=4')))
        self.assertIsNone(verify(complete.rsplit('gpu-painting',1)[0]))
        with self.assertRaises(ValueError):verify(complete+'TEST FAIL')
        with self.assertRaises(ValueError):verify(complete.replace('status=0','status=1'))
        with self.assertRaises(ValueError):verify(complete.replace('unix-ns=1480000000000','unix-ns=1000000000000'))
        with self.assertRaises(ValueError):verify(first+sample(449,2))


if __name__=='__main__':unittest.main()
